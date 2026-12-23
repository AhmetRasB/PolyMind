//! Polymind "memory" screens: RPC adapter between the OpenClaw-protocol UI and the Polymind backend.
//!
//! What the user sees in Settings > Memory, Search and Memory import, backed by `pm-knowledge`:
//! * `polymind.memory.overview`        scopes (personal + every project), counts, on/off state, instruction files
//! * `polymind.memory.entries`         all memories (every scope), with search, incl. disabled ones
//! * `polymind.memory.setDisabled`     keep a memory but never give it to the model (and back)
//! * `polymind.memory.setScopeEnabled` per-project (or personal) memory switch
//! * `polymind.memory.clear`           delete every memory of one scope
//! * `polymind.memory.export`          JSON or Markdown text of all (or one scope's) memories
//! * `polymind.memory.importPreview`   parse pasted text / Markdown / JSON into a reviewable list
//! * `polymind.memory.import`          save the reviewed list
//! * `webSearch.status`                which web search the agents have, and the free options in the catalog
//!
//! Add / edit / forget keep using `polymind.memory.add|update|forget` (polymind_studio). Memories the agent saves with
//! the `remember` tool land in the same table, so they show up here (project memories are keyed by the project folder).

use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use pm_knowledge::{text::strip_unreadable, InstructionOptions, Memory};
use pm_types::PmError;
use serde_json::{json, Value};

use crate::ctx::UiCtx;
use crate::wire::{now, p_bool, p_str, p_str_list, p_u64, RpcError, RpcResult};

/// Methods this module answers (advertised in the hello frame).
pub const METHODS: &[&str] = &[
    "polymind.memory.overview",
    "polymind.memory.entries",
    "polymind.memory.setDisabled",
    "polymind.memory.setScopeEnabled",
    "polymind.memory.clear",
    "polymind.memory.export",
    "polymind.memory.importPreview",
    "polymind.memory.import",
    "webSearch.status",
];

/// Largest pasted import (characters) and largest number of items one import may carry.
const MAX_IMPORT_CHARS: usize = 2_000_000;
const MAX_IMPORT_ITEMS: usize = 1000;
const MAX_MEMORY_CHARS: usize = 2000;
/// Ends a Markdown export line of a switched-off memory; importing the file switches it off again.
const MD_OFF_MARK: &str = " _(off)_";

pub async fn dispatch(ctx: &Arc<UiCtx>, method: &str, p: &Value) -> Option<RpcResult> {
    Some(match method {
        "polymind.memory.overview" => overview(ctx).await,
        "polymind.memory.entries" => entries(ctx, p).await,
        "polymind.memory.setDisabled" => set_disabled(ctx, p).await,
        "polymind.memory.setScopeEnabled" => set_scope_enabled(ctx, p).await,
        "polymind.memory.clear" => clear(ctx, p).await,
        "polymind.memory.export" => export(ctx, p).await,
        "polymind.memory.importPreview" => import_preview(ctx, p).await,
        "polymind.memory.import" => import(ctx, p).await,
        "webSearch.status" => web_search_status(ctx, p).await,
        _ => return None,
    })
}

fn knowledge(ctx: &UiCtx) -> Result<Arc<pm_knowledge::KnowledgeStore>, RpcError> {
    ctx.deps.extras.knowledge.clone().ok_or_else(|| RpcError::unavailable("the memory store is not configured"))
}

/// Refusals of the knowledge store the user reads: English text (`{}` = the variable part), Turkish text, stable
/// `details.code`.
const KNOWLEDGE_ERRORS: &[(&str, &str, &str)] = &[
    ("memory content is empty", "Bellek metni boş.", "empty"),
    ("memory too long (max 2000 characters); store a concise fact", "Bellek metni çok uzun (en çok 2000 karakter); kısa bir bilgi yazın.", "too_long"),
    ("memory content must be 1-2000 characters", "Bellek metni 1-2000 karakter olmalı.", "too_long"),
    (pm_knowledge::store::DUPLICATE_MEMORY, "Aynı metinde başka bir bellek zaten var.", "duplicate"),
    ("collection name must be 1-80 characters", "Koleksiyon adı 1-80 karakter olmalı.", "collection_name"),
    ("collection `{}` already exists", "\"{}\" adlı bir koleksiyon zaten var.", "collection_exists"),
];

/// A store error in the language of the window that asked, with a code the page can act on. Anything else (a database
/// error) stays as it is. Studio's library and memory methods use it too.
pub(super) fn knowledge_error(e: PmError, tr: bool) -> RpcError {
    if let PmError::Invalid(m) = &e {
        for (en, trm, code) in KNOWLEDGE_ERRORS {
            if let Some(t) = super::feat_automation::tr_lookup(&[(en, trm)], m) {
                return RpcError::invalid(if tr { t } else { m.clone() }).with_detail_code(code);
            }
        }
    }
    e.into()
}

fn unknown_project(ctx: &UiCtx) -> RpcError {
    RpcError::invalid(if crate::translate::prefers_turkish(ctx) { "Böyle bir proje yok." } else { "unknown project" }).with_detail_code("unknown_project")
}

// ------------------------------------------------------------------ scopes

/// One project that can own memories. `key` is what the UI sends back and what new memories are saved under:
/// the project folder (the same value the agent's `remember` tool uses).
#[derive(Clone, Debug)]
struct ProjectScope {
    key: String,
    id: Option<String>,
    name: String,
    path: Option<String>,
    known: bool,
    aliases: Vec<String>,
}

fn basename(s: &str) -> String {
    let t = s.trim_end_matches(['/', '\\']);
    t.rsplit(['/', '\\']).next().filter(|x| !x.is_empty()).unwrap_or(t).to_string()
}

async fn project_scopes(ctx: &UiCtx, memories: &[Memory]) -> Vec<ProjectScope> {
    let mut out: Vec<ProjectScope> = Vec::new();
    for pr in ctx.deps.store.list_projects().await.unwrap_or_default() {
        let path = pr.path.to_string_lossy().to_string();
        let mut aliases = vec![path.clone()];
        if pr.id != path {
            aliases.push(pr.id.clone());
        }
        out.push(ProjectScope { key: path.clone(), id: Some(pr.id), name: pr.name, path: Some(path), known: true, aliases });
    }
    // memories whose project is gone (or was never registered): still visible and editable
    let mut orphans: BTreeMap<String, ()> = BTreeMap::new();
    for m in memories {
        if let Some(pid) = &m.project_id {
            if !out.iter().any(|s| s.aliases.iter().any(|a| a == pid)) {
                orphans.insert(pid.clone(), ());
            }
        }
    }
    for pid in orphans.into_keys() {
        out.push(ProjectScope { key: pid.clone(), id: None, name: basename(&pid), path: Some(pid.clone()), known: false, aliases: vec![pid] });
    }
    out
}

fn scope_of<'a>(scopes: &'a [ProjectScope], project_id: &str) -> Option<&'a ProjectScope> {
    scopes.iter().find(|s| s.aliases.iter().any(|a| a == project_id))
}

fn scope_by_key<'a>(scopes: &'a [ProjectScope], key: &str) -> Option<&'a ProjectScope> {
    scopes.iter().find(|s| s.key == key || s.id.as_deref() == Some(key) || s.aliases.iter().any(|a| a == key))
}

/// Every key the memories of one project may be saved under, the folder first (new ones are saved under it). `None`
/// for a project nobody registered and no memory uses.
async fn project_aliases(ctx: &UiCtx, k: &pm_knowledge::KnowledgeStore, key: &str) -> Result<Option<Vec<String>>, RpcError> {
    let all = k.list_all_memories().await?;
    let scopes = project_scopes(ctx, &all).await;
    Ok(scope_by_key(&scopes, key).map(|s| s.aliases.clone()))
}

struct Flags {
    disabled: HashSet<String>,
    off: HashSet<String>,
}

async fn flags(k: &pm_knowledge::KnowledgeStore) -> Result<Flags, RpcError> {
    Ok(Flags { disabled: k.disabled_memory_ids().await?.into_iter().collect(), off: k.scopes_off().await?.into_iter().collect() })
}

fn scope_enabled(f: &Flags, scope: Option<&ProjectScope>) -> bool {
    match scope {
        None => !f.off.contains(""),
        Some(s) => !s.aliases.iter().any(|a| f.off.contains(a)),
    }
}

fn memory_json(m: &Memory, scopes: &[ProjectScope], f: &Flags) -> Value {
    let (kind, key, name, enabled) = match &m.project_id {
        None => ("personal", Value::Null, Value::Null, scope_enabled(f, None)),
        Some(pid) => {
            let sc = scope_of(scopes, pid);
            (
                "project",
                json!(sc.map(|s| s.key.clone()).unwrap_or_else(|| pid.clone())),
                json!(sc.map(|s| s.name.clone()).unwrap_or_else(|| basename(pid))),
                scope_enabled(f, sc),
            )
        }
    };
    let disabled = f.disabled.contains(&m.id);
    json!({
        "id": m.id,
        "scope": kind,
        "projectKey": key,
        "projectName": name,
        "content": m.content,
        "tags": m.tags,
        "createdAt": m.created_at,
        "updatedAt": m.updated_at,
        "disabled": disabled,
        "scopeEnabled": enabled,
        "active": !disabled && enabled,
    })
}

async fn instruction_files(path: &str) -> Vec<Value> {
    let root = path.to_string();
    tokio::task::spawn_blocking(move || {
        let r = Path::new(&root);
        if !r.is_dir() {
            return Vec::new();
        }
        pm_knowledge::load_project_instructions(r, &InstructionOptions::default())
            .sources
            .iter()
            .map(|s| json!({ "label": s.label, "path": s.path.to_string_lossy(), "chars": s.chars, "truncated": s.truncated }))
            .collect()
    })
    .await
    .unwrap_or_default()
}

async fn overview(ctx: &Arc<UiCtx>) -> RpcResult {
    let Ok(k) = knowledge(ctx) else {
        return Ok(json!({ "available": false, "personal": { "count": 0, "active": 0, "enabled": true }, "projects": [], "total": 0, "revision": "none" }));
    };
    let all = k.list_all_memories().await?;
    let f = flags(&k).await?;
    let scopes = project_scopes(ctx, &all).await;
    let personal: Vec<&Memory> = all.iter().filter(|m| m.project_id.is_none()).collect();
    let personal_on = scope_enabled(&f, None);
    let mut projects = Vec::new();
    for s in &scopes {
        let mine: Vec<&Memory> = all.iter().filter(|m| m.project_id.as_deref().is_some_and(|p| s.aliases.iter().any(|a| a == p))).collect();
        let on = scope_enabled(&f, Some(s));
        let instructions = match (&s.path, s.known) {
            (Some(p), true) => instruction_files(p).await,
            _ => Vec::new(),
        };
        projects.push(json!({
            "key": s.key,
            "id": s.id,
            "name": s.name,
            "path": s.path,
            "known": s.known,
            "count": mine.len(),
            "active": if on { mine.iter().filter(|m| !f.disabled.contains(&m.id)).count() } else { 0 },
            "enabled": on,
            "instructions": instructions,
        }));
    }
    let newest = all.iter().map(|m| m.updated_at).max().unwrap_or(0);
    Ok(json!({
        "available": true,
        "personal": {
            "count": personal.len(),
            "active": if personal_on { personal.iter().filter(|m| !f.disabled.contains(&m.id)).count() } else { 0 },
            "enabled": personal_on,
        },
        "projects": projects,
        "total": all.len(),
        "revision": format!("{}:{}:{}:{}:{}", all.len(), newest, f.disabled.len(), f.off.len(), scopes.len()),
    }))
}

async fn entries(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let k = knowledge(ctx)?;
    let all = k.list_all_memories().await?;
    let f = flags(&k).await?;
    let scopes = project_scopes(ctx, &all).await;
    let wanted = p_str(p, "scope").unwrap_or("all");
    let key = p_str(p, "projectKey");
    let project = match (wanted, key) {
        ("project", Some(key)) => Some(scope_by_key(&scopes, key).ok_or_else(|| unknown_project(ctx))?),
        _ => None,
    };
    // folded like the search index: "istanbul", "ISTANBUL" and "İstanbul" all match
    let tokens: Vec<String> = pm_knowledge::text::fold(p_str(p, "query").unwrap_or("")).split_whitespace().map(str::to_string).collect();
    let limit = p_u64(p, "limit").unwrap_or(1000).clamp(1, 5000) as usize;
    let include_disabled = p_bool(p, "includeDisabled").unwrap_or(true);
    let mut out = Vec::new();
    let mut total = 0usize;
    for m in &all {
        let in_scope = match wanted {
            "personal" => m.project_id.is_none(),
            "project" => match (&project, &m.project_id) {
                (Some(s), Some(pid)) => s.aliases.iter().any(|a| a == pid),
                (None, Some(_)) => true,
                _ => false,
            },
            _ => true,
        };
        if !in_scope || (!include_disabled && f.disabled.contains(&m.id)) {
            continue;
        }
        if !tokens.is_empty() {
            let hay = pm_knowledge::text::fold(&format!("{} {}", m.content, m.tags.join(" ")));
            if !tokens.iter().all(|t| hay.contains(t.as_str())) {
                continue;
            }
        }
        total += 1;
        if out.len() < limit {
            out.push(memory_json(m, &scopes, &f));
        }
    }
    Ok(json!({ "memories": out, "total": total, "truncated": total > out.len() }))
}

async fn set_disabled(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let k = knowledge(ctx)?;
    let id = p_str(p, "id").ok_or_else(|| RpcError::invalid("`id` is required"))?;
    let disabled = p_bool(p, "disabled").ok_or_else(|| RpcError::invalid("`disabled` is required"))?;
    let m = k.set_memory_disabled(id, disabled).await?;
    let all = k.list_all_memories().await?;
    let scopes = project_scopes(ctx, &all).await;
    Ok(json!({ "memory": memory_json(&m, &scopes, &flags(&k).await?) }))
}

async fn set_scope_enabled(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let k = knowledge(ctx)?;
    let enabled = p_bool(p, "enabled").ok_or_else(|| RpcError::invalid("`enabled` is required"))?;
    match p_str(p, "scope") {
        Some("personal") => k.set_scope_enabled("", enabled).await?,
        Some("project") => {
            let key = p_str(p, "projectKey").ok_or_else(|| RpcError::invalid("`projectKey` is required"))?;
            let aliases = match project_aliases(ctx, &k, key).await? {
                Some(a) => a,
                // a project that is gone, with no memories left, may still be switched off: that can be undone
                None if enabled && k.scopes_off().await?.iter().any(|s| s == key) => vec![key.to_string()],
                None => return Err(unknown_project(ctx)),
            };
            for a in aliases {
                k.set_scope_enabled(&a, enabled).await?;
            }
        }
        _ => return Err(RpcError::invalid("`scope` must be \"personal\" or \"project\"")),
    }
    Ok(json!({ "ok": true, "enabled": enabled }))
}

async fn clear(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let k = knowledge(ctx)?;
    let removed = match p_str(p, "scope") {
        Some("personal") => k.clear_memories(None).await?,
        Some("project") => {
            let key = p_str(p, "projectKey").ok_or_else(|| RpcError::invalid("`projectKey` is required"))?;
            let aliases = project_aliases(ctx, &k, key).await?.unwrap_or_else(|| vec![key.to_string()]);
            let mut n = 0;
            for a in aliases {
                n += k.clear_memories(Some(&a)).await?;
            }
            n
        }
        _ => return Err(RpcError::invalid("`scope` must be \"personal\" or \"project\"")),
    };
    Ok(json!({ "removed": removed }))
}

// ------------------------------------------------------------------ export

fn md_one_line(s: &str) -> String {
    // (memories saved by older versions may still hold control or bidi characters)
    strip_unreadable(s).split_whitespace().collect::<Vec<_>>().join(" ")
}

async fn export(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let k = knowledge(ctx)?;
    let all = k.list_all_memories().await?;
    let f = flags(&k).await?;
    let scopes = project_scopes(ctx, &all).await;
    let format = p_str(p, "format").unwrap_or("json");
    if format != "json" && format != "markdown" {
        return Err(RpcError::invalid("`format` must be \"json\" or \"markdown\""));
    }
    let wanted = p_str(p, "scope").unwrap_or("all");
    let key = p_str(p, "projectKey");
    let chosen: Vec<&Memory> = all
        .iter()
        .filter(|m| match (wanted, key) {
            ("personal", _) => m.project_id.is_none(),
            ("project", Some(key)) => scope_by_key(&scopes, key).is_some_and(|s| m.project_id.as_deref().is_some_and(|p| s.aliases.iter().any(|a| a == p))),
            ("project", None) => m.project_id.is_some(),
            _ => true,
        })
        .collect();
    let stamp = now();
    let (content, filename) = if format == "json" {
        let items: Vec<Value> = chosen
            .iter()
            .map(|m| {
                let mut v = memory_json(m, &scopes, &f);
                if let Some(o) = v.as_object_mut() {
                    o.remove("scopeEnabled");
                    o.remove("active");
                }
                v
            })
            .collect();
        let doc = json!({ "format": "polymind-memory", "version": 1, "exportedAt": stamp, "memories": items });
        (serde_json::to_string_pretty(&doc).unwrap_or_default(), "polymind-memories.json")
    } else {
        let mut out = String::from("# Polymind memories\n");
        let personal: Vec<&&Memory> = chosen.iter().filter(|m| m.project_id.is_none()).collect();
        if !personal.is_empty() {
            out.push_str("\n## Personal\n\n");
            for m in personal {
                out.push_str(&md_item(m, &f));
            }
        }
        for s in &scopes {
            let mine: Vec<&&Memory> = chosen.iter().filter(|m| m.project_id.as_deref().is_some_and(|p| s.aliases.iter().any(|a| a == p))).collect();
            if mine.is_empty() {
                continue;
            }
            out.push_str(&format!("\n## Project: {}\n\n", md_one_line(&s.name)));
            for m in mine {
                out.push_str(&md_item(m, &f));
            }
        }
        (out, "polymind-memories.md")
    };
    Ok(json!({ "format": format, "filename": filename, "content": content, "count": chosen.len() }))
}

// ------------------------------------------------------------------ import

#[derive(Debug, Clone, PartialEq)]
struct Parsed {
    content: String,
    tags: Vec<String>,
    /// Switched off in the file (a Polymind JSON export keeps `"disabled": true`).
    disabled: bool,
    /// Scope named inside the file (`personal` / project name), when it names one.
    scope_hint: Option<String>,
}

/// Which text keys hold the memory in a JSON object.
const TEXT_KEYS: &[&str] = &["content", "text", "memory", "fact", "value", "note", "summary"];

fn json_item(v: &Value, hint: Option<String>, out: &mut Vec<Parsed>) {
    match v {
        Value::String(s) => out.push(Parsed { content: s.trim().to_string(), tags: vec![], disabled: false, scope_hint: hint }),
        Value::Object(o) => {
            let text = TEXT_KEYS.iter().find_map(|k| o.get(*k).and_then(Value::as_str));
            let Some(text) = text else { return };
            let tags = match o.get("tags") {
                Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).map(str::to_string).collect(),
                Some(Value::String(s)) => s.split(',').map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect(),
                _ => vec![],
            };
            let hint = match (o.get("scope").and_then(Value::as_str), o.get("projectName").and_then(Value::as_str), o.get("projectKey").and_then(Value::as_str)) {
                (Some("personal"), _, _) => Some("personal".to_string()),
                (Some("project"), name, key) => Some(format!("project:{}", name.or(key).unwrap_or(""))),
                _ => hint,
            };
            let disabled = o.get("disabled").and_then(Value::as_bool).unwrap_or(false);
            out.push(Parsed { content: text.trim().to_string(), tags, disabled, scope_hint: hint });
        }
        _ => {}
    }
}

fn parse_json(text: &str) -> Option<Vec<Parsed>> {
    let v: Value = serde_json::from_str(text.trim()).ok()?;
    let mut out = Vec::new();
    let list = match &v {
        Value::Array(a) => a.clone(),
        Value::Object(o) => ["memories", "items", "data", "facts", "entries"].iter().find_map(|k| o.get(*k).and_then(Value::as_array).cloned())?,
        _ => return None,
    };
    for it in &list {
        json_item(it, None, &mut out);
    }
    Some(out)
}

fn strip_bullet(line: &str) -> Option<&str> {
    let t = line.trim_start();
    for b in ["- [ ] ", "- [x] ", "- [X] ", "- ", "* ", "+ ", "\u{2022} "] {
        if let Some(r) = t.strip_prefix(b) {
            return Some(r);
        }
    }
    let digits = t.chars().take_while(char::is_ascii_digit).count();
    if digits > 0 && digits <= 4 {
        let rest = &t[digits..];
        for sep in [". ", ") "] {
            if let Some(r) = rest.strip_prefix(sep) {
                return Some(r);
            }
        }
    }
    None
}

/// `s` without `prefix` when it starts with it, ignoring ASCII case (`prefix` is ASCII).
fn strip_prefix_ascii_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let head = s.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix).then(|| &s[prefix.len()..])
}

fn md_item(m: &Memory, f: &Flags) -> String {
    let off = if f.disabled.contains(&m.id) { MD_OFF_MARK } else { "" };
    format!("- {}{off}\n", md_one_line(&m.content))
}

fn parse_text(text: &str) -> Vec<Parsed> {
    let mut out: Vec<Parsed> = Vec::new();
    let mut hint: Option<String> = None;
    let mut cur: Option<String> = None;
    let flush = |cur: &mut Option<String>, hint: &Option<String>, out: &mut Vec<Parsed>| {
        if let Some(c) = cur.take() {
            let c = c.trim().to_string();
            let (c, disabled) = match c.strip_suffix(MD_OFF_MARK.trim_start()) {
                Some(rest) if !rest.trim().is_empty() => (rest.trim_end().to_string(), true),
                _ => (c, false),
            };
            if !c.is_empty() {
                out.push(Parsed { content: c, tags: vec![], disabled, scope_hint: hint.clone() });
            }
        }
    };
    let has_bullets = text.lines().any(|l| strip_bullet(l).is_some());
    for raw in text.lines() {
        let line = raw.trim_end();
        let t = line.trim();
        if t.is_empty() {
            flush(&mut cur, &hint, &mut out);
            continue;
        }
        if t.starts_with('#') {
            flush(&mut cur, &hint, &mut out);
            let title = t.trim_start_matches('#').trim().trim_end_matches(':').trim();
            // Turkish capital dotted I lowercases to "i" + a combining dot: fold it first ("KİŞİSEL" -> "kişisel")
            let low = title.replace('\u{130}', "i").to_lowercase();
            if low == "personal" || low == "kisisel" || low == "ki\u{15f}isel" {
                hint = Some("personal".into());
            } else if let Some(name) = strip_prefix_ascii_ci(title, "project:").or_else(|| strip_prefix_ascii_ci(title, "proje:")) {
                // the name keeps its original casing (it is cut from `title`, never from the lowercased copy,
                // whose byte offsets differ for letters such as "İ")
                hint = Some(format!("project:{}", name.trim()));
            }
            continue;
        }
        if t == "---" || t == "***" || t.starts_with("```") {
            flush(&mut cur, &hint, &mut out);
            continue;
        }
        if let Some(item) = strip_bullet(line) {
            flush(&mut cur, &hint, &mut out);
            cur = Some(item.trim().to_string());
        } else if has_bullets && cur.is_some() && line.starts_with([' ', '\t']) {
            // an indented continuation of the previous bullet
            if let Some(c) = cur.as_mut() {
                c.push(' ');
                c.push_str(t);
            }
        } else if has_bullets {
            // unbulleted prose between bullets: its own entry
            flush(&mut cur, &hint, &mut out);
            cur = Some(t.to_string());
        } else {
            // no bullets at all: one memory per line, as the import page says ("one fact per line")
            flush(&mut cur, &hint, &mut out);
            cur = Some(t.to_string());
        }
    }
    flush(&mut cur, &hint, &mut out);
    out
}

fn parse_import(text: &str, format: &str) -> (String, Vec<Parsed>) {
    let trimmed = text.trim_start();
    let looks_json = trimmed.starts_with('[') || trimmed.starts_with('{');
    match format {
        "json" => ("json".into(), parse_json(text).unwrap_or_default()),
        "markdown" | "text" => ("markdown".into(), parse_text(text)),
        _ => {
            if looks_json {
                if let Some(v) = parse_json(text) {
                    return ("json".into(), v);
                }
            }
            ("markdown".into(), parse_text(text))
        }
    }
}

fn clean_tags(tags: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in tags {
        let t = t.trim().replace(',', " ");
        let t = t.trim().to_string();
        if !t.is_empty() && t.chars().count() <= 40 && !out.contains(&t) {
            out.push(t);
        }
    }
    out.truncate(8);
    out
}

/// Resolve a scope hint from the file against the known projects. `None` project = personal.
fn resolve_target(hint: Option<&str>, default_scope: &str, default_key: Option<&str>, scopes: &[ProjectScope]) -> (String, Option<String>) {
    let by_default = || match (default_scope, default_key) {
        ("project", Some(k)) => ("project".to_string(), Some(scope_by_key(scopes, k).map(|s| s.key.clone()).unwrap_or_else(|| k.to_string()))),
        _ => ("personal".to_string(), None),
    };
    match hint {
        Some("personal") => ("personal".into(), None),
        Some(h) if h.starts_with("project:") => {
            let name = h["project:".len()..].trim().to_lowercase();
            match scopes.iter().find(|s| s.name.to_lowercase() == name || s.key.to_lowercase() == name) {
                Some(s) => ("project".into(), Some(s.key.clone())),
                None => by_default(),
            }
        }
        _ => by_default(),
    }
}

async fn import_preview(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let k = knowledge(ctx)?;
    let text = p_str(p, "text").unwrap_or("");
    if text.trim().is_empty() {
        return Err(RpcError::invalid("nothing to import: paste text or choose a file"));
    }
    if text.chars().count() > MAX_IMPORT_CHARS {
        return Err(RpcError::invalid("that file is too large to import as memories (limit 2 million characters)"));
    }
    let (format, parsed) = parse_import(text, p_str(p, "format").unwrap_or("auto"));
    let all = k.list_all_memories().await?;
    let scopes = project_scopes(ctx, &all).await;
    let default_scope = p_str(p, "scope").unwrap_or("personal");
    let default_key = p_str(p, "projectKey");
    if default_scope == "project" && default_key.is_none() {
        return Err(RpcError::invalid("choose a project to import into"));
    }
    if default_scope == "project" && default_key.is_some_and(|k| scope_by_key(&scopes, k).is_none()) {
        return Err(unknown_project(ctx));
    }
    let existing: HashSet<(Option<String>, String)> = all
        .iter()
        .map(|m| {
            let key = m.project_id.as_deref().map(|pid| scope_of(&scopes, pid).map(|s| s.key.clone()).unwrap_or_else(|| pid.to_string()));
            (key, m.content.trim().to_string())
        })
        .collect();
    let mut seen: HashSet<(Option<String>, String)> = HashSet::new();
    let mut items = Vec::new();
    let (mut n_new, mut n_dup, mut n_bad) = (0, 0, 0);
    // The limit counts what can still be imported: entries already saved do not use it up, so a long file can be
    // brought in over several imports. Rows that cannot be imported are listed up to the same number.
    let mut truncated = false;
    for (i, it) in parsed.into_iter().enumerate() {
        if n_new >= MAX_IMPORT_ITEMS || items.len() >= 2 * MAX_IMPORT_ITEMS {
            truncated = true;
            break;
        }
        let (scope, key) = resolve_target(it.scope_hint.as_deref(), default_scope, default_key, &scopes);
        // as the store saves it, so duplicates are recognised
        let content = strip_unreadable(&it.content).trim().to_string();
        let marker = (key.clone(), content.clone());
        let chars = content.chars().count();
        let (status, note) = if content.is_empty() {
            ("empty", "empty")
        } else if chars > MAX_MEMORY_CHARS {
            ("tooLong", "longer than 2000 characters")
        } else if existing.contains(&marker) || !seen.insert(marker) {
            ("duplicate", "already saved")
        } else {
            ("new", "")
        };
        match status {
            "new" => n_new += 1,
            "duplicate" => n_dup += 1,
            _ => n_bad += 1,
        }
        items.push(json!({
            "index": i,
            "content": content,
            "tags": clean_tags(&it.tags),
            "scope": scope,
            "projectKey": key,
            "projectName": key.as_ref().map(|k| scope_by_key(&scopes, k).map(|s| s.name.clone()).unwrap_or_else(|| basename(k))),
            "status": status,
            "note": note,
            "disabled": it.disabled,
        }));
    }
    Ok(json!({
        "format": format,
        "items": items,
        "counts": { "new": n_new, "duplicate": n_dup, "invalid": n_bad },
        "truncated": truncated,
    }))
}

async fn import(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let k = knowledge(ctx)?;
    let items = p.get("items").and_then(Value::as_array).ok_or_else(|| RpcError::invalid("`items` is required"))?;
    if items.len() > MAX_IMPORT_ITEMS {
        return Err(RpcError::invalid("too many items in one import"));
    }
    let all = k.list_all_memories().await?;
    let scopes = project_scopes(ctx, &all).await;
    let (mut imported, mut duplicates) = (0usize, 0usize);
    let mut failed: Vec<Value> = Vec::new();
    // `(scope key, content)` saved earlier in this same import: a repeat is a duplicate, not a new memory
    let mut saved_now: HashSet<(Option<String>, String)> = HashSet::new();
    let tr = crate::translate::prefers_turkish(ctx);
    let fail = |i: usize, e: RpcError| json!({ "index": i, "error": e.message, "code": e.details.as_ref().map(|d| d["code"].clone()) });
    for (i, it) in items.iter().enumerate() {
        let content = strip_unreadable(it.get("content").and_then(Value::as_str).unwrap_or(""));
        let content = content.trim();
        let tags = clean_tags(&p_str_list(it, "tags"));
        let project = match it.get("scope").and_then(Value::as_str) {
            Some("project") => {
                let key = it.get("projectKey").and_then(Value::as_str).unwrap_or("");
                if key.is_empty() {
                    failed.push(fail(i, RpcError::invalid(if tr { "Proje seçilmedi." } else { "no project chosen" }).with_detail_code("no_project")));
                    continue;
                }
                // as in `memory.add`: a project nobody registered and no memory uses is never created by an import
                let Some(s) = scope_by_key(&scopes, key) else {
                    failed.push(fail(i, unknown_project(ctx)));
                    continue;
                };
                Some(s.key.clone())
            }
            _ => None,
        };
        let before = all.iter().any(|m| {
            m.content.trim() == content
                && match (&m.project_id, &project) {
                    (None, None) => true,
                    (Some(a), Some(b)) => scope_of(&scopes, a).map(|s| s.key.as_str()).unwrap_or(a.as_str()) == b.as_str(),
                    _ => false,
                }
        });
        let marker = (project.clone(), content.to_string());
        if before || saved_now.contains(&marker) {
            // already saved (possibly under another alias of the same project, which `remember` would not
            // recognise and would store a second time): nothing to write
            duplicates += 1;
            continue;
        }
        match k.remember(project.as_deref(), content, &tags).await {
            Ok(m) => {
                // a memory exported while switched off comes back switched off
                if it.get("disabled").and_then(Value::as_bool) == Some(true) {
                    if let Err(e) = k.set_memory_disabled(&m.id, true).await {
                        tracing::warn!("import: could not switch memory {} off: {e}", m.id);
                    }
                }
                saved_now.insert(marker);
                imported += 1;
            }
            Err(e) => failed.push(fail(i, knowledge_error(e, tr))),
        }
    }
    Ok(json!({ "imported": imported, "duplicates": duplicates, "failed": failed }))
}

// ------------------------------------------------------------------ web search

async fn web_search_status(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let builtin = ctx.deps.tools.as_ref().is_some_and(|t| t.specs().iter().any(|s| s.name == "web_search"));
    let catalog = pm_mcp::McpManager::catalog();
    let servers = ctx.deps.mcp.list().await;
    let mut providers: Vec<Value> = Vec::new();
    let mut mcp_ready = 0usize;
    // installed search servers (from the catalog's "search" category, or any server exposing a search-like tool)
    for s in &servers {
        let entry = s.config.catalog_id.as_deref().and_then(|id| catalog.iter().find(|e| e.id == id));
        let is_search_cat = entry.is_some_and(|e| e.category == "search");
        let tool_names: Vec<String> = s.tools.iter().map(|t| t.name.clone()).filter(|n| n.to_lowercase().contains("search")).collect();
        if !is_search_cat && tool_names.is_empty() {
            continue;
        }
        let running = s.config.enabled && matches!(s.state, pm_types::McpServerState::Running);
        if running {
            mcp_ready += 1;
        }
        providers.push(json!({
            "id": s.config.name,
            "label": entry.map(|e| e.name.clone()).unwrap_or_else(|| s.config.name.clone()),
            "kind": "mcp",
            "enabled": s.config.enabled,
            "state": serde_json::to_value(s.state).unwrap_or(Value::Null),
            "ready": running,
            "tools": tool_names,
            "error": s.error,
            "catalogId": super::polymind_studio::catalog_id_of(&s.config),
        }));
    }
    let installed_ids: HashSet<String> = servers.iter().filter_map(|s| s.config.catalog_id.clone()).chain(servers.iter().map(|s| s.config.name.clone())).collect();
    let options: Vec<Value> = catalog
        .iter()
        .filter(|e| e.category == "search" && e.free)
        .map(|e| {
            json!({
                "id": e.id,
                "name": e.name,
                "description": e.description,
                "requiresKey": e.requires_key,
                "keyOptional": e.requires_key.is_none() && e.params.values().any(|d| d.trim_start().to_ascii_lowercase().starts_with("(optional)")),
                "requires": e.requires,
                "tags": e.tags,
                "homepage": e.homepage,
                "installed": installed_ids.contains(&e.id),
            })
        })
        .collect();
    let enabled = builtin || mcp_ready > 0;
    let (kind, label, reason) = if builtin && mcp_ready > 0 {
        ("builtin", "Built-in web search plus search servers", "Agents can use the built-in search (DuckDuckGo, no key) and your installed search servers.")
    } else if builtin {
        ("builtin", "Built-in web search (DuckDuckGo)", "Agents can search the web with the built-in tool. It needs no account or key.")
    } else if mcp_ready > 0 {
        ("mcp", "Search through a connected server", "Agents search the web through the search server you installed.")
    } else {
        ("disabled", "Web search is not set up", "Install a free search server from Studio > Marketplace to let agents search the web.")
    };
    Ok(json!({
        "enabled": enabled,
        "provider": if builtin { json!("duckduckgo") } else { Value::Null },
        "agentId": p_str(p, "agentId").unwrap_or("main"),
        "model": {
            "provider": p_str(p, "modelProvider").unwrap_or("polymind"),
            "id": p_str(p, "modelId").unwrap_or("default"),
            "runtime": "polymind",
        },
        "route": { "kind": kind, "label": label, "reason": reason, "testable": false },
        "providers": providers,
        "builtin": { "available": builtin, "engine": if builtin { json!("DuckDuckGo") } else { Value::Null }, "needsKey": false },
        "mcpReady": mcp_ready,
        "freeOptions": options,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(v: &[Parsed]) -> Vec<&str> {
        v.iter().map(|p| p.content.as_str()).collect()
    }

    #[test]
    fn markdown_bullets_numbers_and_continuations() {
        let t = "# Notes\n\n- Prefers dark mode\n* Uses pnpm\n  not npm\n1. Lives in Izmir\n2) Likes short answers\n- [x] Done thing\n";
        let v = parse_text(t);
        assert_eq!(texts(&v), vec!["Prefers dark mode", "Uses pnpm not npm", "Lives in Izmir", "Likes short answers", "Done thing"]);
    }

    #[test]
    fn plain_lines_and_paragraphs() {
        assert_eq!(texts(&parse_text("one fact\nanother fact\nthird")), vec!["one fact", "another fact", "third"]);
        // one memory per line, also when blank lines group them (the duplicate stays visible as its own row)
        assert_eq!(
            texts(&parse_text("I prefer short answers\nI like Rust\nI like Rust\n\nuses tabs not spaces")),
            vec!["I prefer short answers", "I like Rust", "I like Rust", "uses tabs not spaces"]
        );
        assert!(parse_text("   \n\n").is_empty());
    }

    #[test]
    fn headings_set_scope_hints() {
        let t = "## Personal\n- likes tea\n\n## Project: Acme API\n- uses axum\n";
        let v = parse_text(t);
        assert_eq!(v[0].scope_hint.as_deref(), Some("personal"));
        assert_eq!(v[1].scope_hint.as_deref(), Some("project:Acme API"));
    }

    #[test]
    fn unicode_headings_never_panic_and_keep_the_name() {
        // "İ" grows by one byte when lowercased; seven of them used to underflow the slice offset
        let v = parse_text("# Proje: İİİİİİİİ\n- a fact\n");
        assert_eq!(v[0].scope_hint.as_deref(), Some("project:İİİİİİİİ"));
        let v = parse_text("# PROJE: İstanbul Şube\n- b fact\n");
        assert_eq!(v[0].scope_hint.as_deref(), Some("project:İstanbul Şube"));
        let v = parse_text("## KİŞİSEL\n- çay sever\n");
        assert_eq!(v[0].scope_hint.as_deref(), Some("personal"));
        // a heading shorter than the prefix, or with a multi-byte letter where the prefix would end
        assert_eq!(parse_text("# Proj\n- c\n")[0].scope_hint, None);
        assert_eq!(parse_text("# Projeç\n- d\n")[0].scope_hint, None);
    }

    #[test]
    fn json_shapes() {
        let (f, v) = parse_import(r#"["a fact", "b fact"]"#, "auto");
        assert_eq!(f, "json");
        assert_eq!(texts(&v), vec!["a fact", "b fact"]);
        let (_, v) = parse_import(r#"{"memories":[{"content":"x","tags":["t1","t2"],"scope":"project","projectName":"Acme"},{"text":"y"}]}"#, "auto");
        assert_eq!(texts(&v), vec!["x", "y"]);
        assert_eq!(v[0].tags, vec!["t1", "t2"]);
        assert_eq!(v[0].scope_hint.as_deref(), Some("project:Acme"));
        // not valid JSON: falls back to text
        let (f, v) = parse_import("[just a bracket line", "auto");
        assert_eq!(f, "markdown");
        assert_eq!(v.len(), 1);
    }

    #[test]
    fn json_export_keeps_switched_off_memories_off() {
        let (_, v) = parse_import(r#"{"format":"polymind-memory","memories":[{"content":"x","disabled":true},{"content":"y"}]}"#, "auto");
        assert!(v[0].disabled);
        assert!(!v[1].disabled);
    }

    #[test]
    fn markdown_off_mark_round_trips() {
        let v = parse_text("## Personal\n- quiet fact _(off)_\n- loud fact\n");
        assert_eq!(texts(&v), vec!["quiet fact", "loud fact"]);
        assert!(v[0].disabled && !v[1].disabled);
    }

    #[test]
    fn target_resolution() {
        let scopes = vec![ProjectScope { key: "/w/acme".into(), id: Some("p1".into()), name: "Acme".into(), path: Some("/w/acme".into()), known: true, aliases: vec!["/w/acme".into(), "p1".into()] }];
        assert_eq!(resolve_target(Some("personal"), "project", Some("/w/acme"), &scopes), ("personal".into(), None));
        assert_eq!(resolve_target(Some("project:acme"), "personal", None, &scopes), ("project".into(), Some("/w/acme".into())));
        assert_eq!(resolve_target(Some("project:nope"), "personal", None, &scopes), ("personal".into(), None));
        assert_eq!(resolve_target(None, "project", Some("p1"), &scopes), ("project".into(), Some("/w/acme".into())));
    }

    #[test]
    fn store_refusals_are_coded_and_follow_the_language() {
        let e = || PmError::Invalid("memory too long (max 2000 characters); store a concise fact".into());
        assert_eq!(knowledge_error(e(), false).message, "memory too long (max 2000 characters); store a concise fact");
        let tr = knowledge_error(e(), true);
        assert!(tr.message.starts_with("Bellek metni çok uzun"), "{tr}");
        assert_eq!(tr.details.unwrap()["code"], "too_long");
        assert!(knowledge_error(PmError::Invalid("something else".into()), true).details.is_none());
    }

    #[test]
    fn tags_are_cleaned() {
        assert_eq!(clean_tags(&["a, b".into(), " ".into(), "a, b".into()]), vec!["a  b"]);
    }

    #[test]
    fn basename_handles_both_separators() {
        assert_eq!(basename("C:\\work\\acme\\"), "acme");
        assert_eq!(basename("/w/acme"), "acme");
    }
}
