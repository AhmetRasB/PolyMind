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
//! # Which project role a chat has
//!
//! One rule, answered by one function ([`Book::project_role`]) for every caller: **the role of the closest registered
//! project that has one, walking outward from the folder the chat is in now.** Projects without a role are passed over.
//! * Links are followed at that moment, so a link that is pointed elsewhere takes the chat along.
//! * While the folder cannot be found (a missing link, a drive that is not there) the walk starts where the folder was the
//!   last time it was found. That place is noted for every chat (`sessions::KV_HOME`).
//! * When the walk finds no role, it is made once more from the project the chat was opened in by its id. The link that
//!   project's folder may be by now is followed too; while it leads nowhere, the walk goes by the registered path.
//! * Several projects can be the same folder (a registered folder was replaced by a link to another one). Then the chat may
//!   do only what all their roles allow, so one more role never loosens it. Projects without a role do not count, and
//!   neither does the order in which they were registered or opened.
//! * Limit: this is looked at before a run starts, not during it, so when a link is moved while a run is going (or waits
//!   for an approval), that run goes on in the new place with the rules of the old one.
//! * A folder that does not answer in time (a drive that hangs, see [`folders`]) is not the same as a missing one: where the
//!   chat is, is not found out. Nothing runs in it ([`before_run`]), and a change of the roles takes no role off it and
//!   allows it nothing new. What the change allows less counts there at once, going by the place noted before; the rest
//!   follows before its next run. Chats elsewhere go on.
//! * Limit: a project that was replaced by a link on a drive that hangs is known by its path only until the drive answers.
//! * Limit: a chat from before places were noted has no note at all. While its link is missing nobody can tell its project,
//!   so a change of the role does not reach it then. It follows before its next run with the link back when the note next to
//!   it says that its rules are a role's, or when it has none. When it has rules and it was not noted who set them, they
//!   count as the user's choice and stay.
//!
//! The role of the chat's agent comes before that of a project. A chat that carries rules of a role and has none by this
//! rule follows the chats above it, whose rules it started with. A chat made under one whose rules the user took off stays
//! on the global rules like that one (`sessions::inherit_rules_from`).
//!
//! Every chat is brought in line with it on every change of a role ([`commit`]), when a project is registered or removed
//! ([`ProjectsChange`]), when a chat is made ([`apply_to_new_session`], and [`settle_new_children`] for one made under
//! another) and before a run starts ([`before_send`]). A chat
//! that has no role any more gets the global rules back, without YOLO; one that never had one is left alone.
//!
//! The same goes for the global rules: what the user changes in the approvals settings while the global role is on is
//! noted next to the assignment (`byHand`) and stays when the role goes.
//!
//! Roles never carry YOLO: "approve everything including dangerous actions" stays a deliberate, acknowledged switch in
//! the approvals settings. Taking a role away, editing or deleting it never turns YOLO on either, for every chat or for
//! one, whatever was stored before the role; the answer says so.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use pm_types::{AgentProfile, AutoApprove, Project, SessionKind, SessionMeta};
use serde_json::{json, Map, Value};

use super::kv_put;
use self::folders::{look, Clues, Looked, Registered};
use crate::ctx::{UiCtx, KV_SETTINGS};
use crate::methods::feat_channels::{hidden_in_text, nothing_to_see, WRONG_TYPE};
use crate::methods::polymind_coding::{check_allowlist, listed_tools};
use crate::methods::sessions::{inherit_rules_from, is_internal, lock_rules, only_fields, parse_rules_from, project_not_found, set_rules_from, unknown_field, forget_chat, RulesFrom, KV_HOME, KV_RULES_FROM};
use crate::translate::prefers_turkish;
use crate::wire::*;

mod folders;
#[cfg(test)]
mod tests19;

/// How long a run waits to find out where its chat is.
const RUN_WAITS: Duration = Duration::from_secs(3);
/// How long a change of the roles or projects waits for the folders of all chats.
const CHANGE_WAITS: Duration = Duration::from_secs(2);
/// The same with [`lock_rules`] held, for what was not looked at before the lock was taken. Every send waits meanwhile.
const LOCKED_WAITS: Duration = Duration::from_secs(1);
/// How long anybody waits for the folder of a project that is not the chat's own.
const PROJECT_WAITS: Duration = Duration::from_secs(1);

/// The roles the user made, each with rules that may name tools.
pub(crate) const KV_ROLES: &str = "access/roles";
/// Who has which role, and the global rules from before a role (see [`assignments`]).
pub(crate) const KV_ASSIGN: &str = "access/role-assign";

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

/// A stored object, empty when there is none. A failed read is an error: taken for "no roles" it would loosen the chats
/// that have one, and the next change would be stored over the rest.
async fn read_object(ctx: &UiCtx, key: &str) -> Result<Map<String, Value>, RpcError> {
    Ok(match ctx.deps.store.kv_get(key).await? {
        Some(Value::Object(m)) => m,
        _ => Map::new(),
    })
}

async fn custom_roles(ctx: &UiCtx) -> Result<Vec<Role>, RpcError> {
    let m = read_object(ctx, KV_ROLES).await?;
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
    Ok(out)
}

pub(crate) async fn all_roles(ctx: &UiCtx) -> Result<Vec<Role>, RpcError> {
    let mut v = builtin_roles();
    v.extend(custom_roles(ctx).await?);
    Ok(v)
}

async fn role_by_id(ctx: &UiCtx, id: &str) -> Result<Option<Role>, RpcError> {
    Ok(all_roles(ctx).await?.into_iter().find(|r| r.id == id))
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

/// `{agents:{id:{roleId,previousTools,tools}}, projects:{id:{roleId}}, global:{roleId,previous,byHand?}}`.
async fn assignments(ctx: &UiCtx) -> Result<Map<String, Value>, RpcError> {
    let mut m = read_object(ctx, KV_ASSIGN).await?;
    for k in ["agents", "projects"] {
        if !m.get(k).is_some_and(Value::is_object) {
            m.insert(k.into(), json!({}));
        }
    }
    Ok(m)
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
    let roles = all_roles(ctx).await?;
    let asg = assignments(ctx).await?;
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
    let before = Book::load(ctx).await?;
    let mut m = read_object(ctx, KV_ROLES).await?;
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
    if before.roles.iter().any(|r| !r.builtin && same_name(&r.name, name) && r.id != id) {
        return Err(refuse(ctx, "ROLE_NAME_TAKEN", "a role with this name exists already", "Bu adda bir rol zaten var."));
    }
    // Names a saved role has may stay, also in a copy of it, when their server is off and lists nothing. Read under the
    // lock: a server that changes takes its tools out of the roles (`forget_tool_approvals`).
    let had: Vec<String> = before.roles.iter().flat_map(|r| r.aa.mcp_tool_allowlist.iter().cloned()).collect();
    check_allowlist(&json!(aa.mcp_tool_allowlist), &had, &listed_tools(ctx), prefers_turkish(ctx))?;
    m.insert(id.clone(), json!({ "id": id, "name": name, "description": description, "autoApprove": serde_json::to_value(&aa).unwrap_or(Value::Null), "tools": tools }));
    kv_put(ctx, KV_ROLES, m).await?;
    let role = role_by_id(ctx, &id).await?.ok_or_else(|| RpcError::invalid("role not saved"))?;
    // Everything that uses this role follows the edit.
    let (done, kept) = reapply(ctx, before, &role).await?;
    drop(_g);
    super::changed(ctx, "roles");
    let mut out = json!({ "role": role.to_value(), "reapplied": done.changed });
    say_tools_stayed(ctx, &mut out, kept);
    Ok(out)
}

pub(super) async fn delete(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let id = p_str(p, "id").ok_or_else(|| RpcError::invalid("id required"))?;
    if builtin_roles().iter().any(|b| b.id == id) {
        return Err(refuse(ctx, "ROLE_BUILTIN", "built-in roles cannot be deleted", "Hazır roller silinemez."));
    }
    let _g = ctx.config_lock.lock().await;
    let before = Book::load(ctx).await?;
    if before.role(id).is_none() {
        return Err(unknown_role(ctx));
    }
    // Detach it first so no agent is left with the tool list of a role that no longer exists. An agent that was deleted
    // meanwhile only loses its row, otherwise a later role with the same id would silently inherit the assignment.
    let mut asg = before.asg.clone();
    let mut tools_kept = 0;
    for (kind, key) in [("agent", "agents"), ("project", "projects")] {
        for target in before.targets(key, id) {
            match detach(ctx, &before, kind, &target, &mut asg).await {
                Ok(gone) => tools_kept += usize::from(gone.tools_kept),
                Err(e) => tracing::warn!("role removed from a {kind} that could not be restored: {}", e.message),
            }
            if let Some(o) = asg.get_mut(key).and_then(Value::as_object_mut) {
                o.remove(&target);
            }
        }
    }
    let mut global_held = false;
    if before.global_role_id() == Some(id) {
        global_held = detach(ctx, &before, "global", "", &mut asg).await?.yolo_held;
    }
    // the chats before the role itself: when that fails the role is still there to be deleted again
    let done = commit(ctx, &before, asg, None).await?;
    let mut m = read_object(ctx, KV_ROLES).await?;
    m.remove(id);
    kv_put(ctx, KV_ROLES, m).await?;
    drop(_g);
    super::changed(ctx, "roles");
    let mut out = json!({ "deleted": id });
    say_yolo_stayed_off(ctx, &mut out, global_held, done.yolo_held);
    say_tools_stayed(ctx, &mut out, tools_kept);
    Ok(out)
}

/// The roles, who they are assigned to and the registered projects, at one moment.
struct Book {
    asg: Map<String, Value>,
    roles: Vec<Role>,
    /// `(id, folder)`, the one registered first comes first.
    projects: Vec<(String, PathBuf)>,
}

/// The rules the roles give a chat, and the targets they come from (`"agents" | "projects"` and the ids: more than one when
/// several projects are one folder).
struct Given<'a> {
    kind: &'static str,
    ids: Vec<&'a str>,
    rules: AutoApprove,
}

impl Book {
    async fn load(ctx: &UiCtx) -> Result<Book, RpcError> {
        let mut projects = ctx.deps.store.list_projects().await?;
        projects.sort_by(registered_first);
        let projects = projects.into_iter().map(|p| (p.id, p.path)).collect();
        Ok(Book { asg: assignments(ctx).await?, roles: all_roles(ctx).await?, projects })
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
        !with_roles(&self.asg).is_empty()
    }

    /// Which project role a chat has: that of the first folder with one on its way outward (see the top of this file), with
    /// the projects it comes from. `outward`: the projects around the chat, folder by folder, the closest first
    /// ([`Places`]). Nothing else decides about project roles.
    fn project_role(&self, outward: &[Vec<String>]) -> Option<Given<'_>> {
        outward.iter().find_map(|same_folder| {
            let here = self.projects.iter().map(|(id, _)| id).filter(|id| same_folder.contains(id));
            let roles: Vec<(&str, &Role)> = here.filter_map(|id| self.assigned("projects", id).map(|r| (id.as_str(), r))).collect();
            let rules = roles.iter().map(|(_, r)| r.aa.clone()).reduce(|a, b| stricter(&a, &b))?;
            Some(Given { kind: "projects", ids: roles.iter().map(|(id, _)| *id).collect(), rules })
        })
    }

    /// The rules a role gives this chat itself: the role of its agent first, then of its project.
    fn own<'a>(&'a self, s: &'a SessionMeta, places: &'a Places) -> Option<Given<'a>> {
        let agent = s.agent_profile_id.as_deref().and_then(|a| self.assigned("agents", a).map(|r| Given { kind: "agents", ids: vec![a], rules: r.aa.clone() }));
        agent.or_else(|| self.project_role(places.outward(&s.id)))
    }

    /// Whether [`Book::given`] goes by a folder that did not answer.
    fn undecided(&self, s: &SessionMeta, places: &Places) -> bool {
        let mut seen = HashSet::new();
        let mut at = Some(s);
        while let Some(c) = at.filter(|c| seen.insert(c.id.as_str())) {
            let of_agent = c.agent_profile_id.as_deref().is_some_and(|a| self.assigned("agents", a).is_some());
            if !of_agent && places.late.contains(&c.id) {
                return true;
            }
            if s.auto_approve.is_none() || self.own(c, places).is_some() {
                return false;
            }
            at = c.parent_id.as_ref().and_then(|p| places.chats.get(p));
        }
        false
    }

    /// Like [`Book::own`]. A chat with rules may have them from the chats above it: a chat made under another one starts
    /// with its rules.
    fn given<'a>(&'a self, s: &'a SessionMeta, places: &'a Places) -> Option<Given<'a>> {
        let mut seen = HashSet::new();
        let mut at = Some(s);
        while let Some(c) = at.filter(|c| seen.insert(c.id.as_str())) {
            let own = self.own(c, places);
            if own.is_some() || s.auto_approve.is_none() {
                return own;
            }
            at = c.parent_id.as_ref().and_then(|p| places.chats.get(p));
        }
        None
    }
}

/// The ids of the projects that have a role.
fn with_roles(asg: &Map<String, Value>) -> HashSet<&str> {
    asg.get("projects").and_then(Value::as_object).into_iter().flatten().map(|(id, _)| id.as_str()).collect()
}

/// The order in which projects were registered.
pub(crate) fn registered_first(a: &Project, b: &Project) -> std::cmp::Ordering {
    (a.created_at, &a.id).cmp(&(b.created_at, &b.id))
}

/// Some chats, with those above them, and what is stored about where they are.
struct Scene {
    chats: HashMap<String, SessionMeta>,
    /// The stored notes about who set their rules, and about their places.
    rules: HashMap<String, Value>,
    homes: HashMap<String, Value>,
    clues: HashMap<String, Clues>,
}

impl Scene {
    async fn load(ctx: &UiCtx, chats: Vec<SessionMeta>, projects: &[(String, PathBuf)]) -> Result<Scene, RpcError> {
        let rules = notes_of(ctx, KV_RULES_FROM, &chats).await?;
        let homes = notes_of(ctx, KV_HOME, &chats).await?;
        let chats: HashMap<String, SessionMeta> = chats.into_iter().map(|s| (s.id.clone(), s)).collect();
        let path_of = |id: &str| projects.iter().find(|(p, _)| p == id).map(|(_, path)| path.clone());
        let noted_at = |id: &str| {
            let home = homes.get(id).and_then(|h| h.get("folder")).and_then(Value::as_str).map(PathBuf::from);
            // a build before this one noted the project instead
            home.or_else(|| path_of(rules.get(id)?.get("project")?.as_str()?))
        };
        let clues_of = |s: &SessionMeta| {
            // a chat made under another one in the same folder: where that one was
            let mut seen = HashSet::new();
            let mut at = Some(s);
            let mut noted = None;
            while let Some(c) = at.filter(|c| noted.is_none() && c.cwd == s.cwd && seen.insert(c.id.as_str())) {
                noted = noted_at(&c.id);
                at = c.parent_id.as_ref().and_then(|p| chats.get(p));
            }
            Clues { folder: s.cwd.clone(), noted, project: s.project_id.as_deref().and_then(path_of) }
        };
        let clues = chats.values().filter(|s| !is_internal(s)).map(|s| (s.id.clone(), clues_of(s))).collect();
        Ok(Scene { chats, rules, homes, clues })
    }

    /// Adds to `looked` where these chats and the projects in `roles` are, as far as it is not in there. Every chat is
    /// waited for up to `limit`.
    async fn look(&self, projects: &[(String, PathBuf)], roles: &HashSet<&str>, limit: Duration, looked: &mut Looked) {
        let chats: HashSet<Clues> = self.clues.values().filter(|c| !looked.contains_key(c)).cloned().collect();
        let with_role = projects.iter().filter(|(id, _)| roles.contains(id.as_str())).map(|(_, path)| Clues::of(path));
        let others = with_role.filter(|c| !looked.contains_key(c) && !chats.contains(c)).collect();
        let (chats, others) = tokio::join!(look(chats, limit), look(others, limit.min(PROJECT_WAITS)));
        looked.extend(chats.into_iter().chain(others));
    }
}

/// Some chats, with those above them, and where they are.
struct Places {
    chats: HashMap<String, SessionMeta>,
    /// Chat id -> the projects around it, folder by folder, the closest first.
    outward: HashMap<String, Vec<Vec<String>>>,
    /// The notes about who set their rules.
    rules_from: HashMap<String, RulesFrom>,
    /// The chats whose place was noted before.
    known: HashSet<String>,
    /// The chats whose folder did not answer in time. `outward` goes by the place noted before and by paths alone.
    late: HashSet<String>,
}

/// The stored values `<prefix><chat id>` of these chats.
async fn notes_of(ctx: &UiCtx, prefix: &str, chats: &[SessionMeta]) -> Result<HashMap<String, Value>, RpcError> {
    let store = &ctx.deps.store;
    if chats.len() > 8 {
        let all = store.kv_list(prefix).await?;
        return Ok(all.into_iter().filter_map(|(k, v)| k.strip_prefix(prefix).map(|id| (id.to_string(), v))).collect());
    }
    let mut out = HashMap::new();
    for s in chats {
        if let Some(v) = store.kv_get(&format!("{prefix}{}", s.id)).await? {
            out.insert(s.id.clone(), v);
        }
    }
    Ok(out)
}

impl Places {
    /// Finds out where these chats are and notes it for the time their folder cannot be found. `projects`: all that may
    /// count, `roles`: those of them that have a role. `looked`: what was found out before [`lock_rules`] was taken; only
    /// the rest is looked at here. `None`: no project has a role, so the folders do not matter now.
    async fn load(ctx: &UiCtx, chats: Vec<SessionMeta>, projects: &[(String, PathBuf)], roles: &HashSet<&str>, looked: Option<Looked>) -> Result<Places, RpcError> {
        let scene = Scene::load(ctx, chats, projects).await?;
        let mut places = Places { outward: HashMap::new(), rules_from: HashMap::new(), known: scene.homes.keys().cloned().collect(), late: HashSet::new(), chats: HashMap::new() };
        places.rules_from = scene.rules.iter().filter_map(|(id, v)| parse_rules_from(v).map(|f| (id.clone(), f))).collect();
        if let Some(mut looked) = looked {
            scene.look(projects, roles, LOCKED_WAITS, &mut looked).await;
            let registered = Registered::new(projects, &looked);
            for (id, clue) in &scene.clues {
                let Some(seen) = looked.get(clue).and_then(Option::as_ref) else {
                    places.late.insert(id.clone());
                    places.outward.insert(id.clone(), registered.around(&clue.guess()));
                    continue;
                };
                let home = json!({ "folder": seen.found.as_ref().or(clue.noted.as_ref()) });
                if scene.homes.get(id) != Some(&home) {
                    ctx.deps.store.kv_set(&format!("{KV_HOME}{id}"), &home).await?;
                }
                places.outward.insert(id.clone(), registered.around(seen));
            }
        }
        places.chats = scene.chats;
        Ok(places)
    }

    fn outward(&self, chat: &str) -> &[Vec<String>] {
        self.outward.get(chat).map(Vec::as_slice).unwrap_or_default()
    }
}

/// Only what both sets of rules allow.
fn stricter(a: &AutoApprove, b: &AutoApprove) -> AutoApprove {
    let both = |f: fn(&AutoApprove) -> bool| (a.yolo || f(a)) && (b.yolo || f(b));
    let list = match (a.yolo, b.yolo) {
        (true, _) => b.mcp_tool_allowlist.clone(),
        (false, true) => a.mcp_tool_allowlist.clone(),
        // a tool counts as allowed when it is listed, or when every tool is
        _ => {
            let mut list: Vec<String> = a.mcp_tool_allowlist.iter().filter(|t| b.mcp || b.mcp_tool_allowlist.contains(t)).cloned().collect();
            if a.mcp && !b.mcp {
                let more: Vec<String> = b.mcp_tool_allowlist.iter().filter(|t| !list.contains(t)).cloned().collect();
                list.extend(more);
            }
            list
        }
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

/// `rules` allow nothing that `other` does not.
fn within(rules: &AutoApprove, other: &AutoApprove) -> bool {
    AutoApprove { notify: rules.notify, ..stricter(rules, other) } == *rules
}

/// The new rules of a chat and the note about who set them.
type Settled = (Option<AutoApprove>, Option<RulesFrom>);

/// How a chat without rules of its own stands to a role.
#[derive(Clone, Copy, PartialEq)]
enum Reach {
    /// The role was just put on its agent or project: it gets it, also when the user took the rules off it before.
    PutOn,
    /// It gets the role unless the user took the rules off it.
    Known,
    /// From a build that did not note that the user took the rules off: it only gets a role that allows nothing new.
    Unknown,
}

/// Bring one chat in line with the role it has. `was` and `now` are the rules a role gives it before a change (`None` also
/// when that is not known) and now, `global` the global ones. `None`: the chat stays as it is. While YOLO is on for every
/// chat, a chat whose role went does not go back to following the global rules: it gets them without YOLO, noted as left
/// by a role.
fn settle(current: Option<&AutoApprove>, from: Option<&RulesFrom>, was: Option<&AutoApprove>, now: Option<&AutoApprove>, global: &AutoApprove, reach: Reach) -> Option<Settled> {
    let role = |r: &AutoApprove, on: bool| Some((Some(r.clone()), Some(RulesFrom::Role(r.clone(), on))));
    let Some(current) = current else {
        let now = now?;
        return match (reach, from) {
            (Reach::Known | Reach::Unknown, Some(RulesFrom::User)) => None,
            (Reach::Unknown, _) if !within(now, global) => Some((None, Some(RulesFrom::User))),
            _ => role(now, true),
        };
    };
    match (from, now) {
        (Some(RulesFrom::Role(written, on)), Some(now)) if written == current => (now != current || !on).then(|| role(now, true)).flatten(),
        // left by a role that went earlier
        (Some(RulesFrom::Role(written, false)), None) if written == current && was.is_none() => None,
        (Some(RulesFrom::Role(written, _)), None) if written == current && global.yolo => role(&no_yolo(global.clone()), false),
        (Some(RulesFrom::Role(written, _)), None) if written == current => Some((None, None)),
        // chosen by the user, or changed after the role wrote it
        (Some(_), _) => None,
        // Not noted (a chat from before notes were kept) and just what the role gave: the role's, or the same choice made
        // by the user. It never gets more than it has now, and it does not go back to following the global rules.
        (None, _) if was == Some(current) => Some(stricter(current, now.unwrap_or(global))).filter(|s| s != current).map(|s| (Some(s), None)),
        (None, _) => None,
    }
}

/// Settle one chat and store it. Call with [`lock_rules`] held. Returns the chat when its rules changed. `yolo_held` counts
/// a chat that lost its role and would run everything unasked if it followed the global rules again.
async fn settle_chat(ctx: &UiCtx, meta: &SessionMeta, from: Option<&RulesFrom>, was: Option<&AutoApprove>, now: Option<&AutoApprove>, reach: Reach, yolo_held: &mut usize) -> Result<Option<SessionMeta>, RpcError> {
    let id = &meta.id;
    let global = ctx.deps.engine.config().auto_approve;
    if let (Some(current), None, true) = (&meta.auto_approve, now, global.yolo) {
        let lost = match from {
            Some(RulesFrom::Role(written, on)) => written == current && (*on || was.is_some()),
            Some(RulesFrom::User) => false,
            None => was == Some(current),
        };
        *yolo_held += usize::from(lost);
    }
    let Some((rules, note)) = settle(meta.auto_approve.as_ref(), from, was, now, &global, reach) else { return Ok(None) };
    // The note first: when the second write fails the chat has other rules than the note says and counts as the user's.
    if rules.is_some() || note.is_some() {
        set_rules_from(ctx, id, note.as_ref()).await?;
    }
    if rules == meta.auto_approve {
        return Ok(None);
    }
    let read = meta.auto_approve.clone();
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
            forget_chat(ctx, id).await;
            Ok(None)
        }
        Err(e) => Err(e.into()),
    }
}

/// What a change of the roles did to the chats.
#[derive(Default)]
pub(crate) struct Done {
    /// Chats that got other rules.
    changed: usize,
    /// Chats that lost their role while YOLO is on for every chat, and still ask.
    yolo_held: usize,
    /// Chats of the target a role was just put on that keep the rules the user chose for them.
    kept: Vec<SessionMeta>,
    /// Chats whose folder did not answer: they get the rest of the change before they run.
    late: usize,
}

/// The projects before and after a change.
fn all_projects(before: &Book, now: &[(String, PathBuf)]) -> Vec<(String, PathBuf)> {
    let gone = before.projects.iter().filter(|(id, _)| !now.iter().any(|(a, _)| a == id));
    now.iter().chain(gone).cloned().collect()
}

/// Bring every chat in line with the roles and projects as they are now. `before` is how they were, `assigned` the target a
/// role was just put on (`("agents" | "projects", id)`). Call with [`lock_rules`] held: a chat made meanwhile gets its role
/// either from here or from [`apply_to_new_session`]. `looked`: see [`Places::load`].
async fn settle_all(ctx: &UiCtx, before: &Book, assigned: Option<(&str, &str)>, looked: Option<Looked>) -> Result<Done, RpcError> {
    let after = Book::load(ctx).await?;
    let chats = ctx.deps.store.list_sessions(None, true).await?;
    let projects = all_projects(before, &after.projects);
    let roles = &with_roles(&before.asg) | &with_roles(&after.asg);
    let looked = if roles.is_empty() { None } else { Some(looked.unwrap_or_default()) };
    let places = Places::load(ctx, chats, &projects, &roles, looked).await?;
    let global = ctx.deps.engine.config().auto_approve;
    let mut done = Done::default();
    for s in places.chats.values().filter(|s| !is_internal(s)) {
        let was = before.given(s, &places).map(|g| g.rules);
        let now = after.given(s, &places);
        let reach = match &now {
            Some(g) if assigned.is_some_and(|(kind, id)| kind == g.kind && g.ids.contains(&id)) => Reach::PutOn,
            _ if places.known.contains(&s.id) || s.created_at >= started_ms(ctx) => Reach::Known,
            _ => Reach::Unknown,
        };
        let now = now.map(|g| g.rules);
        let from = places.rules_from.get(&s.id);
        if let (Some(role), Some(current), Reach::PutOn) = (&now, &s.auto_approve, reach) {
            let by_user = match from {
                Some(RulesFrom::User) => true,
                Some(RulesFrom::Role(written, _)) => written != current,
                None => role != current,
            };
            // nobody chose the rules of a sub-agent's chat
            if by_user && s.kind != SessionKind::SubAgent {
                done.kept.push(s.clone());
            }
        }
        if before.undecided(s, &places) || after.undecided(s, &places) {
            done.late += 1;
            // only what allows nothing new
            if !now.as_ref().is_some_and(|now| within(now, s.auto_approve.as_ref().unwrap_or(&global))) {
                continue;
            }
        }
        if let Some(meta) = settle_chat(ctx, s, from, was.as_ref(), now.as_ref(), reach, &mut done.yolo_held).await? {
            ctx.emit_session_changed(&meta, "patch").await;
            done.changed += 1;
        }
    }
    Ok(done)
}

/// Store the assignments and bring every chat in line with them, as one step. Every role change ends here.
async fn commit(ctx: &UiCtx, before: &Book, asg: Map<String, Value>, assigned: Option<(&str, &str)>) -> Result<Done, RpcError> {
    let roles = &with_roles(&before.asg) | &with_roles(&asg);
    let looked = if roles.is_empty() {
        None
    } else {
        // the folders before the lock: messages in other chats do not wait for a slow drive
        let projects = all_projects(before, &Book::load(ctx).await?.projects);
        let scene = Scene::load(ctx, ctx.deps.store.list_sessions(None, true).await?, &projects).await?;
        let mut looked = Looked::new();
        scene.look(&projects, &roles, CHANGE_WAITS, &mut looked).await;
        Some(looked)
    };
    let _rules = lock_rules(ctx).await;
    kv_put(ctx, KV_ASSIGN, asg).await?;
    settle_all(ctx, before, assigned, looked).await
}

/// A project is about to be registered or removed. No role changes until this is finished or dropped.
pub(crate) struct ProjectsChange<'a> {
    _roles: tokio::sync::MutexGuard<'a, ()>,
    before: Book,
}

impl<'a> ProjectsChange<'a> {
    /// Takes `config_lock`.
    pub(crate) async fn begin(ctx: &'a UiCtx) -> Result<ProjectsChange<'a>, RpcError> {
        let _roles = ctx.config_lock.lock().await;
        Ok(ProjectsChange { before: Book::load(ctx).await?, _roles })
    }

    /// The change is stored: the chats follow it. The role of a `removed` project goes with it. The change itself cannot
    /// be taken back, so a failure is only logged: every chat is looked at again before it runs.
    pub(crate) async fn finish(self, ctx: &UiCtx, removed: Option<&str>) -> Done {
        if !self.before.has_project_roles() {
            return Done::default();
        }
        let mut asg = self.before.asg.clone();
        if let (Some(id), Some(rows)) = (removed, asg.get_mut("projects").and_then(Value::as_object_mut)) {
            rows.remove(id);
        }
        commit(ctx, &self.before, asg, None).await.unwrap_or_else(|e| {
            tracing::warn!("the chats could not follow a change of the projects: {}", e.message);
            Done::default()
        })
    }
}

/// [`say_yolo_stayed_off`] for the removal of a project.
pub(crate) fn say_project_role_went(ctx: &UiCtx, out: &mut Value, done: &Done) {
    say_yolo_stayed_off(ctx, out, false, done.yolo_held);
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

/// Says in the answer that agents kept the tool list the user gave them while the role was on.
fn say_tools_stayed(ctx: &UiCtx, out: &mut Value, agents: usize) {
    out["toolsKept"] = json!(agents);
    if agents == 0 {
        return;
    }
    let say = if prefers_turkish(ctx) {
        "Rol açıkken değiştirdiğiniz araç listesi olduğu gibi kaldı."
    } else {
        "The tool list you changed while the role was on stayed as it is."
    };
    let before = out.get("notice").and_then(Value::as_str).map(|n| format!("{n} ")).unwrap_or_default();
    out["notice"] = json!(format!("{before}{say}"));
}

/// The user is about to change the global rules. While a global role is on they are the user's from then on, also when
/// they end up equal to the role's. Call with `config_lock` held.
pub(crate) async fn note_global_choice(ctx: &UiCtx) -> Result<(), RpcError> {
    let mut asg = read_object(ctx, KV_ASSIGN).await?;
    let Some(g) = asg.get_mut("global").and_then(Value::as_object_mut) else { return Ok(()) };
    g.insert("byHand".into(), json!(true));
    kv_put(ctx, KV_ASSIGN, asg).await
}

async fn find_agent(ctx: &UiCtx, key: &str) -> Option<AgentProfile> {
    let k = key.trim().trim_start_matches('@').to_lowercase();
    ctx.load_agents().await.into_iter().find(|a| a.id == key || a.handle.to_lowercase() == k)
}

async fn persist_global(ctx: &UiCtx, aa: &AutoApprove) -> Result<(), RpcError> {
    let mut settings = read_object(ctx, KV_SETTINGS).await?;
    let mut cfg = ctx.deps.engine.config();
    cfg.auto_approve = aa.clone();
    ctx.deps.engine.update_config(cfg);
    settings.insert("autoApprove".into(), serde_json::to_value(aa).unwrap_or(Value::Null));
    kv_put(ctx, KV_SETTINGS, settings).await
}

fn bad_kind() -> RpcError {
    RpcError::invalid("target kind must be agent, project or global")
}

/// The tools of an agent are not those its role wrote (`row`: its assignment): the user changed them since.
fn tools_changed_by_hand(before: &Book, row: &Value, a: &AgentProfile) -> bool {
    let set = |l: &[String]| l.iter().cloned().collect::<HashSet<_>>();
    // an assignment from before the list was noted: what the role has now
    let written = match row.get("tools") {
        Some(_) => Some(p_str_list(row, "tools")),
        None => row.get("roleId").and_then(Value::as_str).and_then(|r| before.role(r)).map(|r| r.tools.clone()),
    };
    written.is_none_or(|w| set(&w) != set(&a.tools))
}

/// Put `role` on one target in `asg`, without the chats ([`commit`] does those). Returns the target's id.
async fn attach(ctx: &UiCtx, before: &Book, role: &Role, kind: &str, target: &str, asg: &mut Map<String, Value>) -> Result<String, RpcError> {
    match kind {
        "agent" => {
            let mut a = find_agent(ctx, target).await.ok_or_else(|| RpcError::invalid("unknown agent"))?;
            // Remember the tool list the user gave the agent, to give it back on removal: the one from before any role
            // touched it, or what the user made of the list of the role before this one.
            let row = asg.get("agents").and_then(|m| m.get(&a.id)).filter(|row| !tools_changed_by_hand(before, row, &a));
            let previous = row.and_then(|row| row.get("previousTools")).cloned().unwrap_or_else(|| json!(a.tools));
            a.tools = role.tools.clone();
            ctx.deps.store.upsert_agent(&a).await?;
            if let Some(m) = asg.get_mut("agents").and_then(Value::as_object_mut) {
                m.insert(a.id.clone(), json!({ "roleId": role.id, "previousTools": previous, "tools": role.tools }));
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

/// What taking a role off one target left as it is.
#[derive(Default)]
struct Left {
    /// YOLO was on for every chat before the role and is off now.
    yolo_held: bool,
    /// The user changed the tools of the agent since the role was put on it.
    tools_kept: bool,
}

/// Take the role off one target in `asg`: the agent gets its old tool list back and the global matrix returns to what it
/// was, both unless they were changed by hand since, and never with YOLO. The chats are left to [`commit`].
async fn detach(ctx: &UiCtx, before: &Book, kind: &str, target: &str, asg: &mut Map<String, Value>) -> Result<Left, RpcError> {
    let mut left = Left::default();
    match kind {
        "agent" => {
            let mut a = find_agent(ctx, target).await.ok_or_else(|| RpcError::invalid("unknown agent"))?;
            if let Some(e) = asg.get_mut("agents").and_then(Value::as_object_mut).and_then(|m| m.remove(&a.id)) {
                left.tools_kept = tools_changed_by_hand(before, &e, &a);
                // an empty list means every tool, so one that is not there is not taken for it
                if !left.tools_kept && e.get("previousTools").is_some_and(Value::is_array) {
                    a.tools = p_str_list(&e, "previousTools");
                    ctx.deps.store.upsert_agent(&a).await?;
                }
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
            let Some(prev) = previous else { return Ok(left) };
            let had_yolo = prev.yolo;
            if !by_hand {
                persist_global(ctx, &no_yolo(prev)).await?;
            }
            left.yolo_held = had_yolo && !ctx.deps.engine.config().auto_approve.yolo;
        }
        _ => return Err(bad_kind()),
    }
    Ok(left)
}

/// After a role was edited: bring every agent / project / global target that uses it up to date. Also returns how many
/// agents keep a tool list that the user changed since the role was put on them.
async fn reapply(ctx: &UiCtx, before: Book, role: &Role) -> Result<(Done, usize), RpcError> {
    let mut asg = before.asg.clone();
    let mut kept = 0;
    for id in before.targets("agents", &role.id) {
        let row = &before.asg["agents"][&id];
        if find_agent(ctx, &id).await.is_some_and(|a| tools_changed_by_hand(&before, row, &a)) {
            kept += 1;
            continue;
        }
        // an agent that is gone keeps its row until the role is removed
        let _ = attach(ctx, &before, role, "agent", &id, &mut asg).await;
    }
    if before.global_role_id() == Some(role.id.as_str()) && !before.global_changed_by_hand(&ctx.deps.engine.config().auto_approve) {
        attach(ctx, &before, role, "global", "", &mut asg).await?;
    }
    Ok((commit(ctx, &before, asg, None).await?, kept))
}

/// Most chats named in the answer of `polymind.roles.assign`.
const KEPT_NAMED: usize = 20;

pub(super) async fn assign(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let role_id = p_str(p, "roleId").ok_or_else(|| RpcError::invalid("roleId required"))?;
    let kind = p_str(p, "kind").ok_or_else(|| RpcError::invalid("kind required (agent | project | global)"))?;
    let target = if kind == "global" { "" } else { p_str(p, "target").ok_or_else(|| RpcError::invalid("target required"))? };
    let _g = ctx.config_lock.lock().await;
    let role = role_by_id(ctx, role_id).await?.ok_or_else(|| unknown_role(ctx))?;
    let before = Book::load(ctx).await?;
    let mut asg = before.asg.clone();
    let id = attach(ctx, &before, &role, kind, target, &mut asg).await?;
    let assigned = match kind {
        "agent" => Some(("agents", id.as_str())),
        "project" => Some(("projects", id.as_str())),
        _ => None,
    };
    let done = commit(ctx, &before, asg, assigned).await?;
    drop(_g);
    super::changed(ctx, "roles");
    let agents = if done.kept.is_empty() { vec![] } else { ctx.load_agents().await };
    let tr = prefers_turkish(ctx);
    let mut kept: Vec<&SessionMeta> = done.kept.iter().collect();
    kept.sort_by_key(|s| (s.archived, std::cmp::Reverse(s.updated_at)));
    let named: Vec<Value> = kept.iter().take(KEPT_NAMED).map(|s| json!({ "key": ctx.key_of(s, &agents), "title": ctx.shown_title(s, tr), "archived": s.archived })).collect();
    Ok(json!({
        "roleId": role.id,
        "kind": kind,
        "target": target,
        "sessionsUpdated": done.changed,
        // chats of this agent or project that keep the mode the user chose, the first of them by name
        "sessionsKept": kept.len(),
        "keptSessions": named,
        // chats whose folder did not answer: they get the role before they run
        "sessionsLate": done.late,
    }))
}

pub(super) async fn unassign(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let kind = p_str(p, "kind").ok_or_else(|| RpcError::invalid("kind required (agent | project | global)"))?;
    let target = if kind == "global" { "" } else { p_str(p, "target").ok_or_else(|| RpcError::invalid("target required"))? };
    let _g = ctx.config_lock.lock().await;
    let before = Book::load(ctx).await?;
    let mut asg = before.asg.clone();
    let left = detach(ctx, &before, kind, target, &mut asg).await?;
    let done = commit(ctx, &before, asg, None).await?;
    drop(_g);
    super::changed(ctx, "roles");
    let mut out = json!({ "kind": kind, "target": target });
    say_yolo_stayed_off(ctx, &mut out, left.yolo_held, done.yolo_held);
    say_tools_stayed(ctx, &mut out, usize::from(left.tools_kept));
    Ok(out)
}

/// New chats that were looked at already (`<boot id>/<chat id>`): the many later announcements of a chat are no reason to
/// look for its folder again. Only changed with [`lock_rules`] held.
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

/// From now on every chat made under another one (a fork, a sub-chat, `/newtask`, a sub-agent) gets the note about its rules
/// and the role it has while the engine still holds the lock of the rules: no change of a role or a tool server can come
/// between the copy of the rules and that.
pub(crate) fn settle_new_children(ctx: &Arc<UiCtx>) {
    let weak = Arc::downgrade(ctx);
    ctx.deps.engine.set_on_child_made(move |id| {
        let weak = weak.clone();
        async move {
            let Some(ctx) = weak.upgrade() else { return Err(pm_types::PmError::Other("the app is closing".into())) };
            // A folder that does not answer is no reason to take the chat away: it has the rules of the one above it, and
            // it is looked at again before it runs.
            let Err(e) = look_at_new(&ctx, &id, i64::MIN, Looked::new()).await else { return Ok(()) };
            tracing::warn!("the rules of a new chat could not be checked: {}", e.message);
            // the engine takes the chat away again
            forget_chat(&ctx, &id).await;
            let say = if prefers_turkish(&ctx) {
                "Yeni sohbetin izin kuralları denetlenemediği için sohbet oluşturulmadı. Yeniden deneyin."
            } else {
                "The new chat was not made because its permission rules could not be checked. Try again."
            };
            Err(pm_types::PmError::Other(say.into()))
        }
    });
}

/// A session was just created: give it the role policy of its agent (first) or project. A session that already has
/// its own matrix (made with an explicit permission mode) is left alone. Call it before the chat is announced and before
/// its first run.
pub(crate) async fn apply_to_new_session(ctx: &UiCtx, session_id: &str) {
    put_role_on_new(ctx, session_id, i64::MIN).await;
}

/// A sub-agent or team member was given this chat and is about to run in it for the first time (the engine's
/// `set_before_child_run`). An error means that its role could not be put on: it must not run. Waits only for
/// [`lock_rules`], which nobody holds while waiting for a run.
pub(crate) async fn before_child_run(ctx: &UiCtx, session_id: &str) -> pm_types::PmResult<()> {
    let r = async {
        // a failure here counts too: the chat may have a copy of the rules of the chat above it, and only a new chat
        // gets the note that lets a role replace them
        if let Some(meta) = try_role_on_new(ctx, session_id, i64::MIN).await? {
            ctx.emit_session_changed(&meta, "patch").await;
        }
        before_run(ctx, session_id).await
    };
    r.await.map_err(|e| pm_types::PmError::Other(e.message))
}

/// [`try_role_on_new`] where nobody waits for the outcome: a failure is logged.
async fn put_role_on_new(ctx: &UiCtx, session_id: &str, since: i64) -> Option<SessionMeta> {
    try_role_on_new(ctx, session_id, since).await.unwrap_or_else(|e| {
        tracing::warn!("the role of a new chat could not be applied: {}", e.message);
        None
    })
}

/// The chat when it got other rules. One made before `since` is not new: it is left alone.
async fn try_role_on_new(ctx: &UiCtx, session_id: &str, since: i64) -> Result<Option<SessionMeta>, RpcError> {
    let mark = format!("{}/{session_id}", ctx.boot_id);
    let seen = || settled().lock().unwrap_or_else(|e| e.into_inner()).contains(&mark);
    if seen() {
        return Ok(None);
    }
    let looked = look_ahead(ctx, session_id, since).await?;
    let _rules = lock_rules(ctx).await;
    if seen() {
        return Ok(None);
    }
    look_at_new(ctx, session_id, since, looked).await?.known(ctx)
}

/// What became of one chat.
enum One {
    /// The chat when it got other rules.
    Settled(Box<Option<SessionMeta>>),
    /// Its folder, or that of the chat it has its rules from, did not answer: nothing was changed.
    NoAnswer,
}

impl One {
    fn known(self, ctx: &UiCtx) -> Result<Option<SessionMeta>, RpcError> {
        match self {
            One::Settled(changed) => Ok(*changed),
            One::NoAnswer => Err(refuse(
                ctx,
                "folder_no_answer",
                "The drive with the folder of this chat is not answering, so its permission rules could not be checked and nothing was started. Check the drive, then try again.",
                "Bu sohbetin klasörünün bulunduğu sürücü yanıt vermiyor; izin kuralları denetlenemediği için hiçbir şey başlatılmadı. Sürücüyü kontrol edip yeniden deneyin.",
            )),
        }
    }
}

/// [`try_role_on_new`] with [`lock_rules`] held. `looked`: see [`Places::load`].
async fn look_at_new(ctx: &UiCtx, session_id: &str, since: i64, looked: Looked) -> Result<One, RpcError> {
    let mark = format!("{}/{session_id}", ctx.boot_id);
    let Some(meta) = ctx.deps.store.get_session(session_id).await? else { return Ok(One::Settled(Box::new(None))) };
    let one = if meta.created_at < since { One::Settled(Box::new(None)) } else { settle_one(ctx, meta, true, looked).await? };
    if matches!(one, One::Settled(_)) {
        settled().lock().unwrap_or_else(|e| e.into_inner()).insert(mark);
    }
    Ok(one)
}

/// The chat, then those above it.
async fn line_of(ctx: &UiCtx, meta: SessionMeta) -> Result<Vec<SessionMeta>, RpcError> {
    let mut line = vec![meta];
    while let Some(up) = line.last().and_then(|c| c.parent_id.clone()).filter(|p| line.iter().all(|c| c.id != *p)) {
        let Some(chat) = ctx.deps.store.get_session(&up).await? else { break };
        line.push(chat);
    }
    Ok(line)
}

/// Finds out where a chat is before [`lock_rules`] is taken, so that nobody else waits for its drive.
async fn look_ahead(ctx: &UiCtx, session_id: &str, since: i64) -> Result<Looked, RpcError> {
    let mut looked = Looked::new();
    let Some(meta) = ctx.deps.store.get_session(session_id).await?.filter(|m| m.created_at >= since && !is_internal(m)) else { return Ok(looked) };
    let book = Book::load(ctx).await?;
    let scene = Scene::load(ctx, line_of(ctx, meta).await?, &book.projects).await?;
    scene.look(&book.projects, &with_roles(&book.asg), RUN_WAITS, &mut looked).await;
    Ok(looked)
}

/// Bring one chat in line with the role it has now. Call with [`lock_rules`] held.
async fn settle_one(ctx: &UiCtx, meta: SessionMeta, new: bool, looked: Looked) -> Result<One, RpcError> {
    if is_internal(&meta) {
        return Ok(One::Settled(Box::new(None)));
    }
    if new {
        inherit_rules_from(ctx, &meta).await?;
    }
    let book = Book::load(ctx).await?;
    let id = meta.id.clone();
    // also without any role: the place of the chat is noted for later
    let places = Places::load(ctx, line_of(ctx, meta).await?, &book.projects, &with_roles(&book.asg), Some(looked)).await?;
    let meta = &places.chats[&id];
    if places.late.contains(&id) || book.undecided(meta, &places) {
        return Ok(One::NoAnswer);
    }
    let reach = if new || places.known.contains(&id) || meta.created_at >= started_ms(ctx) { Reach::Known } else { Reach::Unknown };
    let now = book.given(meta, &places).map(|g| g.rules);
    Ok(One::Settled(Box::new(settle_chat(ctx, meta, places.rules_from.get(&id), None, now.as_ref(), reach, &mut 0).await?)))
}

/// A run is about to start in this chat: its link may point elsewhere by now, or its folder was missing when it was made.
/// An error means that its role is not known: nothing may run in it.
pub(crate) async fn before_run(ctx: &UiCtx, session_id: &str) -> Result<(), RpcError> {
    let looked = look_ahead(ctx, session_id, i64::MIN).await?;
    let changed = {
        let _rules = lock_rules(ctx).await;
        match ctx.deps.store.get_session(session_id).await? {
            Some(meta) => settle_one(ctx, meta, false, looked).await?.known(ctx)?,
            None => None,
        }
    };
    if let Some(meta) = changed {
        ctx.emit_session_changed(&meta, "patch").await;
    }
    Ok(())
}

/// `chat.send` came in. When the role of the chat cannot be found out nothing is sent. A call that names no chat is left to
/// `chat.send` itself to refuse.
pub(super) async fn before_send(ctx: &UiCtx, p: &Value) -> Result<(), RpcError> {
    let Some(key) = p_str(p, "sessionKey") else { return Ok(()) };
    if p_str(p, "idempotencyKey").is_none() {
        return Ok(());
    }
    // the first message to an agent makes its Main chat, as `chat.send` does
    match ctx.resolve_session(key, p_str(p, "agentId"), p_str(p, "retryMessageId").is_none()).await {
        Ok(chat) => before_run(ctx, &chat.id).await,
        Err(_) => Ok(()),
    }
}

/// A run started that no `chat.send` of its own came before (a queued message, meeting tasks). The engine reads the rules
/// again before every tool.
pub(super) async fn on_run_started(ctx: &UiCtx, session_key: &str) {
    let Ok(chat) = ctx.resolve_session(session_key, None, false).await else { return };
    if let Err(e) = before_run(ctx, &chat.id).await {
        tracing::warn!("the role of a chat could not be checked at the start of a run: {}", e.message);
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
    fn a_role_change_never_takes_rules_the_user_chose() {
        let [ro, coder, full] = <[Role; 3]>::try_from(builtin_roles()).ok().unwrap().map(|r| r.aa);
        let guarded = AutoApprove::default();
        assert_eq!(guarded, ro, "the read-only role writes what Guarded writes, so equal rules prove nothing");
        let yolo = AutoApprove { yolo: true, ..guarded.clone() };
        let by_role = |r: &AutoApprove| Some(RulesFrom::Role(r.clone(), true));
        let left = |r: &AutoApprove| Some(RulesFrom::Role(r.clone(), false));
        let known = |current, from: Option<RulesFrom>, was, now, global| settle(current, from.as_ref(), was, now, global, Reach::Known);
        // chosen by the user, or changed after the role wrote it: every change leaves it
        for (was, now) in [(None, Some(&ro)), (Some(&ro), None), (Some(&ro), Some(&full)), (Some(&coder), Some(&ro))] {
            for chosen in [&guarded, &coder, &yolo] {
                assert_eq!(known(Some(chosen), Some(RulesFrom::User), was, now, &yolo), None);
            }
            assert_eq!(known(Some(&guarded), by_role(&coder), was, now, &yolo), None);
        }
        // the role's own: follows it, and goes with it, also when it is not known what was before
        for was in [None, Some(&ro)] {
            assert_eq!(known(Some(&ro), by_role(&ro), was, Some(&coder), &yolo), Some((Some(coder.clone()), by_role(&coder))));
            assert_eq!(known(Some(&ro), by_role(&ro), was, None, &guarded), Some((None, None)));
        }
        assert_eq!(known(Some(&ro), by_role(&ro), Some(&ro), Some(&ro), &yolo), None);
        // but not to YOLO: it gets the global rules without it, and keeps them until it has a role again
        assert_eq!(known(Some(&coder), by_role(&coder), Some(&coder), None, &yolo), Some((Some(guarded.clone()), left(&guarded))));
        assert_eq!(known(Some(&guarded), left(&guarded), None, None, &yolo), None);
        assert_eq!(known(Some(&guarded), left(&guarded), None, None, &coder), None, "a change that is not about this chat");
        assert_eq!(known(Some(&guarded), left(&guarded), None, Some(&coder), &yolo), Some((Some(coder.clone()), by_role(&coder))));
        // a note from a build that did not tell the two apart: gone only when it is known that there was a role
        assert_eq!(known(Some(&ro), left(&ro), Some(&ro), None, &guarded), Some((None, None)));
        // not known who set it: never more than it has, whatever comes after
        assert_eq!(known(Some(&ro), None, Some(&ro), None, &yolo), None);
        assert_eq!(known(Some(&ro), None, Some(&ro), Some(&full), &yolo), None);
        assert_eq!(known(Some(&full), None, Some(&full), None, &guarded), Some((Some(guarded.clone()), None)));
        assert_eq!(known(Some(&guarded), None, None, Some(&full), &yolo), None);
    }

    #[test]
    fn a_chat_without_rules_takes_the_role_unless_the_user_took_it_off() {
        let [ro, _, full] = <[Role; 3]>::try_from(builtin_roles()).ok().unwrap().map(|r| r.aa);
        let guarded = AutoApprove::default();
        let gets = |r: &AutoApprove| Some((Some(r.clone()), Some(RulesFrom::Role(r.clone(), true))));
        let user = RulesFrom::User;
        for reach in [Reach::PutOn, Reach::Known, Reach::Unknown] {
            assert_eq!(settle(None, None, None, None, &guarded, reach), None);
            assert_eq!(settle(None, None, None, Some(&ro), &guarded, reach), gets(&ro));
            assert_eq!(settle(None, Some(&user), None, Some(&ro), &guarded, reach), if reach == Reach::PutOn { gets(&ro) } else { None });
        }
        assert_eq!(settle(None, None, None, Some(&full), &guarded, Reach::Known), gets(&full));
        // from an older build: perhaps the user took this role off
        assert_eq!(settle(None, None, None, Some(&full), &guarded, Reach::Unknown), Some((None, Some(RulesFrom::User))));
        let yolo = AutoApprove { yolo: true, ..guarded };
        assert_eq!(settle(None, None, None, Some(&full), &yolo, Reach::Unknown), gets(&full), "YOLO allowed all of it already");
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
    fn the_projects_around_a_chat_are_found_from_its_folder_outward() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let (outer, inner) = (root.join("a"), root.join("a").join("inner"));
        std::fs::create_dir_all(inner.join("deep")).unwrap();
        let projects: Vec<_> = [("outer", outer.clone()), ("inner", inner.clone()), ("gone", root.join("gone"))].map(|(id, p)| (id.to_string(), p)).into();
        let follow = |clues: Clues, projects: &[(String, PathBuf)]| {
            let looked = projects.iter().map(|(_, p)| Clues::of(p)).map(|c| (c.clone(), Some(Arc::new(c.look())))).collect();
            Registered::new(projects, &looked).around(&clues.look())
        };
        let of = |folder: PathBuf, noted: Option<&PathBuf>, project: Option<&PathBuf>| {
            follow(Clues { folder: Some(folder), noted: noted.cloned(), project: project.cloned() }, &projects).concat()
        };
        assert_eq!(of(outer.clone(), None, None), ["outer"]);
        assert_eq!(of(inner.join("deep"), None, None), ["inner", "outer"]);
        assert_eq!(of(inner.join(".."), None, None), ["outer"]);
        assert!(of(root.clone(), None, None).is_empty());
        // the folder comes first, then the project it was opened in
        assert_eq!(of(root.clone(), None, Some(&inner)), ["inner", "outer"]);
        assert_eq!(of(outer.clone(), None, Some(&root.join("gone"))), ["outer", "gone"]);
        // a folder that is not there: where it was, else by its path
        assert_eq!(of(root.join("gone").join("x"), None, None), ["gone"]);
        assert_eq!(of(root.join("gone").join("x"), Some(&inner), None), ["inner", "outer"]);
        assert_eq!(of(outer.clone(), Some(&inner), None), ["outer"], "it is found: the note does not count");
        #[cfg(unix)]
        {
            let link = root.join("link");
            std::os::unix::fs::symlink(&inner, &link).unwrap();
            assert_eq!(of(link.clone(), None, None), ["inner", "outer"]);
            // a project whose folder is a link to another one now: both are the same folder
            let with_link: Vec<_> = projects.iter().cloned().chain([("linked".to_string(), link.clone())]).collect();
            assert_eq!(follow(Clues::of(&inner), &with_link), [vec!["inner", "linked"], vec!["outer"]]);
            // a chat elsewhere that was opened in it by its id: on from where the link leads, not from where it is
            let by_id = |project: &std::path::Path| follow(Clues { folder: Some(root.clone()), noted: None, project: Some(project.to_path_buf()) }, &with_link);
            assert_eq!(by_id(&link), [vec!["inner", "linked"], vec!["outer"]]);
            // a link that leads nowhere: by its own path
            let lost = outer.join("lost");
            std::os::unix::fs::symlink(root.join("nowhere"), &lost).unwrap();
            assert_eq!(by_id(&lost), [vec!["outer"]]);
        }
    }

    #[test]
    fn projects_without_a_role_are_passed_over() {
        let asg = json!({ "agents": {}, "projects": { "a": { "roleId": "coder" }, "c": { "roleId": "read-only" }, "removed": { "roleId": "full" }, "d": { "roleId": "deleted role" } } });
        let projects = ["a", "b", "c", "d"].map(|id| (id.to_string(), PathBuf::from(id))).into();
        let book = Book { asg: asg.as_object().unwrap().clone(), roles: builtin_roles(), projects };
        let of = |line: &[&str]| {
            let found = book.project_role(&line.iter().map(|s| vec![s.to_string()]).collect::<Vec<_>>()).map(|g| (g.ids.concat(), g.rules));
            found.map(|(ids, rules)| format!("{ids} {}", book.roles.iter().find(|r| r.aa == rules).unwrap().id))
        };
        assert_eq!(of(&["b", "removed", "d", "c", "a"]).as_deref(), Some("c read-only"));
        assert_eq!(of(&["a", "c"]).as_deref(), Some("a coder"));
        assert_eq!(of(&["b", "removed"]), None);
        assert_eq!(of(&[]), None);
    }

    /// QA17 B 1, QA18 B 2: the roles of all projects in one folder count together, in whatever order they are found.
    #[test]
    fn of_projects_in_one_folder_only_what_all_roles_allow_counts() {
        let role = |id: &str, aa: AutoApprove| Role { id: id.into(), name: id.into(), description: String::new(), builtin: false, aa, tools: vec![] };
        let mut roles = builtin_roles();
        roles.push(role("web", AutoApprove { network: true, ..AutoApprove::default() }));
        roles.push(role("edit", AutoApprove { edit_project: true, ..off() }));
        roles.push(role("run", AutoApprove { execute_safe: true, ..off() }));
        let aa = |id: &str| roles.iter().find(|r| r.id == id).unwrap().aa.clone();
        let of = |first: &str, second: &str, third: &str| {
            let asg = json!({ "projects": { "1": { "roleId": first }, "2": { "roleId": second }, "3": { "roleId": third }, "outer": { "roleId": "coder" } } });
            let projects = ["1", "2", "3", "outer"].map(|id| (id.to_string(), PathBuf::from(id))).into();
            let book = Book { asg: asg.as_object().unwrap().clone(), roles: roles.clone(), projects };
            let found = [["1", "2", "3"], ["3", "1", "2"], ["2", "3", "1"]].map(|line| {
                let line = [line.map(String::from).to_vec(), vec!["outer".to_string()]];
                book.project_role(&line).map(|g| (g.ids.join(" "), g.rules)).unwrap()
            });
            assert!(found.iter().all(|f| *f == found[0]), "{found:?}");
            found[0].clone()
        };
        assert_eq!(of("full", "read-only", "coder"), ("1 2 3".into(), aa("read-only")));
        assert_eq!(of("none", "full", "coder"), ("2 3".into(), aa("coder")));
        assert_eq!(of("none", "none", "none"), ("outer".into(), aa("coder")), "a folder without a role is passed over");
        // neither is stricter than the other: only what they share
        assert_eq!(of("web", "coder", "none").1, AutoApprove::default());
        assert_eq!(of("edit", "read-only", "none").1, off());
        // one more role never allows more
        let ids = &["read-only", "coder", "full", "web", "edit", "run"];
        for (a, b, c) in ids.iter().flat_map(|a| ids.iter().flat_map(move |b| ids.iter().map(move |c| (a, b, c)))) {
            assert!(within(&of(a, b, c).1, &of(a, b, "none").1), "{a} {b} {c}");
        }
    }

    /// Every pair of rules: together they allow just what each of them allows, and a list counts like the switch for all.
    #[test]
    fn stricter_allows_just_what_both_allow() {
        use pm_types::RiskLevel::*;
        const KEYS: [&str; 9] = ["readProject", "readAll", "editProject", "editAll", "executeSafe", "executeAll", "browser", "network", "mcp"];
        let rules = |bits: usize, listed: &[&str]| {
            let mut v = serde_json::to_value(off()).unwrap();
            KEYS.iter().enumerate().for_each(|(i, k)| v[k] = json!(bits & (1 << i) != 0));
            v["mcpToolAllowlist"] = json!(listed);
            serde_json::from_value::<AutoApprove>(v).unwrap()
        };
        for a in 0..512 {
            for b in (0..512).step_by(7) {
                let (x, y) = (rules(a, &["t", "u"]), rules(b, &["u", "w"]));
                let both = stricter(&x, &y);
                for r in [ReadOnly, ReadExternal, Write, WriteExternal, ExecuteSafe, Execute, Browser, Network, Mcp, Dangerous] {
                    assert_eq!(both.allows(r), x.allows(r) && y.allows(r), "{a} {b} {r:?}");
                }
                let runs = |r: &AutoApprove, t: &str| r.mcp || r.mcp_tool_allowlist.iter().any(|l| l == t);
                for t in ["t", "u", "w", "z"] {
                    assert_eq!(runs(&both, t), runs(&x, t) && runs(&y, t), "{a} {b} {t}");
                }
            }
            let x = rules(a, &["t", "u"]);
            assert_eq!(stricter(&x, &x), x);
        }
    }

    /// A chat made under another one before any window called (an automation starts a sub-agent) is settled while it is
    /// made: it stays on the global rules like the one above it.
    #[tokio::test]
    async fn a_child_chat_is_settled_before_any_window_is_open() {
        let ctx = crate::methods::polymind_studio::tests::test_ctx().await;
        let new = |parent_id: Option<String>| pm_engine::CreateSessionArgs { parent_id, ..Default::default() };
        let parent = ctx.deps.engine.create_session(new(None)).await.unwrap();
        set_rules_from(&ctx, &parent.id, Some(&RulesFrom::User)).await.unwrap();
        let child = ctx.deps.engine.create_session(new(Some(parent.id))).await.unwrap();
        let note = ctx.deps.store.kv_get(&format!("{KV_RULES_FROM}{}", child.id)).await.unwrap();
        assert_eq!(note, Some(json!({ "by": "user" })));
    }

    #[test]
    fn slugs_are_safe() {
        assert_eq!(slug("My  Review/Role!"), "my-review-role");
        assert_eq!(slug("!!!"), "");
    }
}
