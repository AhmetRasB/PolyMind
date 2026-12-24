//! sessions.* methods (list/describe/create/patch/delete/reset/resolve/subscribe/groups).

use std::sync::Arc;

use pm_engine::CreateSessionArgs;
use pm_types::*;
use serde_json::{json, Value};

use super::Reply;
use crate::convert::*;
use crate::ctx::{UiCtx, KV_GROUPS};
use crate::send::{is_busy, send_message, session_lock, stop_and_wait, SendRequest};
use crate::wire::*;

const KV_CAT: &str = "oc/cat/";
const KV_CREATE_IDEM: &str = "oc/create-idem/";

/// Longest chat title, category or group name kept (characters). A 100 KB title only makes a huge tooltip.
const MAX_LABEL_CHARS: usize = 200;
/// How often a delete starts again because a chat was made under the deleted one meanwhile.
const MAX_DELETE_TRIES: usize = 10;
/// Most chat groups kept.
const MAX_GROUPS: usize = 200;

/// A name the user sees in one line (chat title, category, group), trimmed and capped: no control characters (NUL,
/// newlines), no bidi marks (a title must not read "exe.png" when it is "gnp.exe") and nothing invisible, by the shared
/// name rule. Empty when nothing visible is left.
pub(crate) fn clean_label(s: &str) -> String {
    let one_line = s.replace(['\n', '\r', '\t', '\u{2028}', '\u{2029}'], " ");
    pm_remote_proto::names::clean_name(&one_line, MAX_LABEL_CHARS).unwrap_or_default()
}

/// [`clean_label`] of a name somebody typed. One made only of invisible characters is refused: saved it would look
/// empty, and dropped without a word it would look like a rename that did nothing.
fn typed_label(ctx: &UiCtx, raw: &str) -> Result<String, RpcError> {
    let name = clean_label(raw);
    if name.is_empty() && !raw.trim().is_empty() {
        return Err(RpcError::invalid(say(ctx, "The name has no visible characters.", "Adda görünen bir karakter yok.")).with_detail_code("name_invisible"));
    }
    Ok(name)
}

/// An error message in the language of the screen.
pub(crate) fn say(ctx: &UiCtx, en: &str, tr: &str) -> String {
    if crate::translate::prefers_turkish(ctx) { tr.to_string() } else { en.to_string() }
}

/// One `sessions.create` with a given idempotency key at a time: a double click must make one chat, not two. Every fork
/// takes it too: its number is counted from the forks that exist, so two at once would get the same one.
pub(crate) fn create_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

fn defaults_value(ctx: &UiCtx) -> Value {
    let (provider, model) = target_to_ref(&ctx.deps.engine.config().default_target);
    json!({ "modelProvider": provider, "model": model, "contextTokens": Value::Null })
}

async fn row_with_category(ctx: &UiCtx, meta: &SessionMeta, agents: &[AgentProfile], parent_key: Option<String>) -> Value {
    let mut r = ctx.row(meta, agents, parent_key);
    if let Ok(Some(c)) = ctx.deps.store.kv_get(&format!("{KV_CAT}{}", meta.id)).await {
        if let Some(c) = c.as_str() {
            r["category"] = json!(c);
        }
    }
    r
}

/// Council member runs: internal throw-away sessions, never shown in the list or in search results.
pub(crate) fn is_internal(s: &SessionMeta) -> bool {
    s.kind == SessionKind::SubAgent && s.title.starts_with(pm_council::INTERNAL_SESSION_TITLE)
}

/// Lower-cased `s` for matching, with the byte offset in `s` of every byte of the result (plus one past the end).
/// Folds per character so offsets stay exact, and maps the Turkish dotted capital `İ` to a plain `i` (Rust's
/// `to_lowercase` gives `i` + a combining dot, which would neither match "istanbul" nor keep offsets aligned).
/// With `loose` also without accents (`ş` -> `s`, `ı` -> `i`, `é` -> `e`, combining marks dropped): the transcript
/// search index ignores diacritics, so "gunes" finds "Güneş" and the snippet must find it too.
pub(crate) fn fold_with(s: &str, loose: bool) -> (String, Vec<usize>) {
    let mut out = String::with_capacity(s.len());
    let mut map = Vec::with_capacity(s.len() + 1);
    for (i, c) in s.char_indices() {
        let before = out.len();
        if c == 'İ' {
            out.push('i');
        } else if loose && ('\u{300}'..='\u{36f}').contains(&c) {
            // a combining accent (decomposed text): nothing
        } else if loose {
            out.extend(c.to_lowercase().map(base_letter));
        } else {
            out.extend(c.to_lowercase());
        }
        map.extend(std::iter::repeat_n(i, out.len() - before));
    }
    map.push(s.len());
    (out, map)
}

/// The plain letter under a lower-case accented Latin letter (Turkish and the common Western European ones).
fn base_letter(c: char) -> char {
    match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'č' => 'c',
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ę' | 'ě' => 'e',
        'ğ' => 'g',
        'ì' | 'í' | 'î' | 'ï' | 'ı' | 'ī' => 'i',
        'ñ' | 'ń' | 'ň' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ő' => 'o',
        'ś' | 'ş' | 'š' => 's',
        'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' => 'u',
        'ý' | 'ÿ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        _ => c,
    }
}

/// Whether `haystack` contains `needle`, ignoring case and accents (the chat list's title filter).
fn loose_contains(haystack: &str, needle: &str) -> bool {
    fold_with(haystack, true).0.contains(&fold_with(needle, true).0)
}

/// The search snippet for a transcript hit: ~60 bytes either side of the first match of `query`. Tried in order:
/// the whole query by case, then also ignoring accents, then each of its words (longest first), because the search
/// index matches words in any order and without accents. A hit whose shown text has none of them (the match was in
/// an attached file) gets the start of the message. None for a message without text.
fn snippet_for(text: &str, query: &str) -> Option<String> {
    if text.trim().is_empty() {
        return None;
    }
    let mut words: Vec<&str> = query.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    words.sort_by_key(|w| std::cmp::Reverse(w.len()));
    let strict = fold_with(text, false);
    let loose = fold_with(text, true);
    let needles = std::iter::once((fold_with(query, false).0, false))
        .chain(std::iter::once((fold_with(query, true).0, true)))
        .chain(words.into_iter().map(|w| (fold_with(w, true).0, true)));
    for (needle, is_loose) in needles {
        if needle.is_empty() {
            continue;
        }
        let (folded, map) = if is_loose { &loose } else { &strict };
        if let Some(at) = folded.find(&needle) {
            return Some(cut_around(text, map[at], map[at + needle.len()]));
        }
    }
    Some(cut_around(text, 0, 60))
}

/// `text[at..match_end]` with ~60 bytes either side, on char boundaries, newlines flattened, `…` where cut.
fn cut_around(text: &str, at: usize, match_end: usize) -> String {
    let start = text.char_indices().map(|(i, _)| i).find(|&i| i + 60 >= at).unwrap_or(0);
    let end = text.char_indices().map(|(i, _)| i).find(|&i| i >= match_end + 60).unwrap_or(text.len());
    let mut snippet = text[start..end].replace(['\r', '\n'], " ");
    if start > 0 {
        snippet.insert(0, '…');
    }
    if end < text.len() {
        snippet.push('…');
    }
    snippet
}

/// The wire key of `meta`'s parent chat (for `spawnedBy`), None for a top-level chat.
async fn parent_key_of(ctx: &UiCtx, meta: &SessionMeta, agents: &[AgentProfile]) -> Option<String> {
    let pid = meta.parent_id.as_deref()?;
    ctx.deps.store.get_session(pid).await.ok().flatten().map(|pm| ctx.key_of(&pm, agents))
}

pub(crate) async fn list(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let store = &ctx.deps.store;
    let archived = p.get("archived");
    let include_archived = !matches!(archived, None | Some(Value::Bool(false)) | Some(Value::Null));
    let only_archived = matches!(archived, Some(Value::Bool(true)));
    let mut sessions = store.list_sessions(p_str(p, "projectId"), include_archived).await?;
    // Council member runs are internal throw-away sessions: never part of the user's chat list.
    sessions.retain(|s| !is_internal(s));
    let agents = ctx.load_agents().await;

    let by_id: std::collections::HashMap<String, SessionMeta> = sessions.iter().map(|s| (s.id.clone(), s.clone())).collect();
    if only_archived {
        sessions.retain(|s| s.archived);
    }
    if let Some(a) = p_str(p, "agentId") {
        let a = sanitize_agent_id(a);
        sessions.retain(|s| ctx.agent_id_of(s, &agents) == a);
    }
    if let Some(sb) = p_str(p, "spawnedBy") {
        if let Ok(parent) = ctx.resolve_session(sb, None, false).await {
            sessions.retain(|s| s.parent_id.as_deref() == Some(parent.id.as_str()));
        } else {
            sessions.clear();
        }
    }
    if p_bool(p, "excludeSubagents").unwrap_or(false) {
        sessions.retain(|s| s.kind != SessionKind::SubAgent);
    }
    let tr = crate::translate::prefers_turkish(ctx);
    if let Some(q) = p_str(p, "search") {
        // the name as stored, or as this window shows it
        sessions.retain(|s| loose_contains(&s.title, q) || loose_contains(&ctx.shown_title(s, tr), q));
    }
    if let Some(pin) = p_bool(p, "pinned") {
        sessions.retain(|s| s.pinned == pin);
    }
    if let Some(w) = p_str(p, "workspaceDir") {
        sessions.retain(|s| s.cwd.as_ref().is_some_and(|c| c.display().to_string() == w));
    }
    if let Some(l) = p_str(p, "label") {
        sessions.retain(|s| s.title == l || ctx.shown_title(s, tr) == l);
    }
    if let Some(g) = p_str(p, "group") {
        let mut keep = Vec::new();
        for s in sessions {
            let c = store.kv_get(&format!("{KV_CAT}{}", s.id)).await.ok().flatten();
            if c.as_ref().and_then(Value::as_str) == Some(g) {
                keep.push(s);
            }
        }
        sessions = keep;
    }
    sessions.sort_by_key(|s| std::cmp::Reverse(s.updated_at));
    let total = sessions.len();
    let offset = p_u64(p, "offset").unwrap_or(0) as usize;
    let limit = p_u64(p, "limit").unwrap_or(500).clamp(1, 2000) as usize;
    let page: Vec<SessionMeta> = sessions.into_iter().skip(offset).take(limit).collect();
    let mut rows = Vec::with_capacity(page.len());
    for s in &page {
        let pk = s.parent_id.as_ref().and_then(|pid| by_id.get(pid)).map(|pm| ctx.key_of(pm, &agents));
        rows.push(row_with_category(ctx, s, &agents, pk).await);
    }
    let end = offset + rows.len();
    let has_more = end < total;
    Ok(json!({
        "ts": now(),
        "path": "polymind.db",
        "count": rows.len(),
        "totalCount": total,
        "limitApplied": limit,
        "offset": offset,
        "nextOffset": if has_more { json!(end) } else { Value::Null },
        "hasMore": has_more,
        "defaults": defaults_value(ctx),
        "sessions": rows,
    }))
}

/// Real transcript search for the command palette: matches message text, newest first.
pub(crate) async fn search(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let query = p_str(p, "query").map(str::trim).unwrap_or("");
    if query.is_empty() {
        return Ok(json!({ "results": [], "sessions": [] }));
    }
    let limit = p_u64(p, "limit").unwrap_or(25).clamp(1, 25) as usize;
    // like `sessions.list`: true = archived chats only, "all" = both
    let archived = p.get("archived");
    let include_archived = !matches!(archived, None | Some(Value::Bool(false)) | Some(Value::Null));
    let only_archived = matches!(archived, Some(Value::Bool(true)));
    let hits = ctx.deps.store.search_messages(query, 200).await?;
    let agents = ctx.load_agents().await;
    let mut results = Vec::new();
    let mut rows: Vec<Value> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (meta, msg) in hits {
        if results.len() >= limit {
            break;
        }
        if (meta.archived && !include_archived) || (!meta.archived && only_archived) || is_internal(&meta) {
            continue;
        }
        let role = match msg.role {
            Role::User => "user",
            Role::Assistant => "assistant",
            _ => continue,
        };
        let Some(snippet) = snippet_for(&msg.text(), query) else { continue };
        let key = ctx.key_of(&meta, &agents);
        results.push(json!({
            "sessionKey": key,
            "sessionId": meta.id,
            "messageId": msg.id,
            "role": role,
            "timestamp": msg.created_at.max(0),
            "snippet": snippet,
            "score": 1.0,
        }));
        if seen.insert(meta.id.clone()) && rows.len() < 25 {
            rows.push(row_with_category(ctx, &meta, &agents, None).await);
        }
    }
    Ok(json!({ "results": results, "sessions": rows }))
}

pub(crate) async fn describe(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let key = p_str(p, "key").or_else(|| p_str(p, "sessionKey")).ok_or_else(|| RpcError::invalid("key required"))?;
    match ctx.resolve_session(key, p_str(p, "agentId"), true).await {
        Ok(meta) => {
            let agents = ctx.load_agents().await;
            let pk = match &meta.parent_id {
                Some(pid) => ctx.deps.store.get_session(pid).await?.map(|pm| ctx.key_of(&pm, &agents)),
                None => None,
            };
            let mut out = json!({ "session": row_with_category(ctx, &meta, &agents, pk).await });
            if p_bool(p, "includeNativeSubagents").unwrap_or(false) {
                let kids = ctx.deps.store.child_sessions(&meta.id).await.unwrap_or_default();
                let children: Vec<Value> = kids
                    .iter()
                    .filter(|k| k.kind == SessionKind::SubAgent)
                    .map(|k| {
                        let st = ctx.session_status_of(&k.id).0.unwrap_or("done");
                        json!({ "id": ctx.key_of(k, &agents), "label": ctx.shown_title(k, crate::translate::prefers_turkish(ctx)), "status": st })
                    })
                    .collect();
                out["nativeSubagents"] = json!({ "coverage": "live", "children": children, "truncated": false });
            }
            Ok(out)
        }
        Err(_) => Ok(json!({ "session": Value::Null })),
    }
}

pub(crate) async fn subscribe(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let has_list_params = p.as_object().is_some_and(|o| o.keys().any(|k| !matches!(k.as_str(), "includeMessageBodies")));
    if has_list_params {
        let list = list(ctx, p).await?;
        return Ok(json!({ "subscribed": true, "list": list }));
    }
    Ok(json!({ "subscribed": true }))
}

/// The `permissionMode` param, checked. `None` when it is left out or `null`: a new chat then has no mode of its own, and
/// [`patch`] tells the two apart (`policy::check_params` relies on both). A blank or a value of another type is refused,
/// or the caller would believe the mode was set.
fn permission_mode_param(ctx: &UiCtx, p: &Value) -> Result<Option<(AgentMode, AutoApprove)>, RpcError> {
    let v = match p.get("permissionMode") {
        None | Some(Value::Null) => return Ok(None),
        Some(v) => v,
    };
    v.as_str().and_then(|s| parse_permission_mode(s.trim())).map(Some).ok_or_else(|| {
        let shown: String = v.as_str().map(clean_label).unwrap_or_else(|| v.to_string()).chars().take(80).collect();
        RpcError::invalid(say(ctx, &format!("invalid permissionMode: {shown}"), &format!("geçersiz izin modu: {shown}"))).with_detail_code("bad_permission_mode")
    })
}

// ------------------------------------------------- who set the rules of a chat

/// `access/rules-from/<chat id>`: whether the auto-approve rules stored on a chat were chosen for it or put there by a
/// role. The rules alone do not tell: the read-only role has the same ones as Guarded.
pub(crate) const KV_RULES_FROM: &str = "access/rules-from/";

/// `access/home/<chat id>` = `{folder}`: where the folder of a chat was the last time it was found, links followed (`null`:
/// never found). Its project role goes by it while the folder cannot be found.
pub(crate) const KV_HOME: &str = "access/home/";

/// Remove what is noted about the rules of a chat that is gone.
pub(crate) async fn forget_chat(ctx: &UiCtx, id: &str) {
    for kv in [KV_RULES_FROM, KV_HOME] {
        let _ = ctx.deps.store.kv_delete(&format!("{kv}{id}")).await;
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum RulesFrom {
    /// Chosen for this chat by the user. On a chat without rules: the user took them off, it follows the global ones.
    User,
    /// Put there by a role, with the rules it wrote. `true`: the chat has that role. `false`: the role went and these stayed
    /// (or a note from before this was kept). A chat that has other rules now was changed after that.
    Role(AutoApprove, bool),
}

/// Held while the rules of a chat and the note about who set them change together, and by the engine while a chat is made
/// from another one (`Engine::rules_lock`). Taken after every other lock of this module and after `config_lock`; only the
/// engine's own record lock is taken under it.
pub(crate) async fn lock_rules(ctx: &UiCtx) -> tokio::sync::MutexGuard<'_, ()> {
    ctx.deps.engine.rules_lock().lock().await
}

/// Who set the rules of a chat. `None`: not known (a chat from before this was noted, or one without own rules).
async fn rules_from(ctx: &UiCtx, id: &str) -> Result<Option<RulesFrom>, RpcError> {
    Ok(ctx.deps.store.kv_get(&format!("{KV_RULES_FROM}{id}")).await?.as_ref().and_then(parse_rules_from))
}

pub(crate) fn parse_rules_from(v: &Value) -> Option<RulesFrom> {
    match v.get("by").and_then(Value::as_str)? {
        "user" => Some(RulesFrom::User),
        "role" => Some(RulesFrom::Role(serde_json::from_value(v.get("rules")?.clone()).ok()?, p_bool(v, "on") == Some(true))),
        _ => None,
    }
}

pub(crate) async fn set_rules_from(ctx: &UiCtx, id: &str, from: Option<&RulesFrom>) -> Result<(), RpcError> {
    let k = format!("{KV_RULES_FROM}{id}");
    match from {
        Some(RulesFrom::User) => ctx.deps.store.kv_set(&k, &json!({ "by": "user" })).await?,
        Some(RulesFrom::Role(r, on)) => ctx.deps.store.kv_set(&k, &json!({ "by": "role", "rules": r, "on": on })).await?,
        None => ctx.deps.store.kv_delete(&k).await?,
    }
    Ok(())
}

/// A chat made under another one starts with a copy of its rules: note where they came from as well. When the user took the
/// rules off the parent, the new chat stays on the global ones too, unless it is in another place or has another agent:
/// what those give it was never taken off. Call with [`lock_rules`] held.
pub(crate) async fn inherit_rules_from(ctx: &UiCtx, child: &SessionMeta) -> Result<(), RpcError> {
    let Some(parent) = &child.parent_id else { return Ok(()) };
    if rules_from(ctx, &child.id).await?.is_some() {
        return Ok(());
    }
    let Some(from) = rules_from(ctx, parent).await? else { return Ok(()) };
    if child.auto_approve.is_none() {
        let Some(parent) = ctx.deps.store.get_session(parent).await? else { return Ok(()) };
        let same_agent = child.agent_profile_id.is_none() || child.agent_profile_id == parent.agent_profile_id;
        let same_place = child.cwd == parent.cwd && child.project_id == parent.project_id;
        if from != RulesFrom::User || parent.auto_approve.is_some() || !same_agent || !same_place {
            return Ok(());
        }
    }
    set_rules_from(ctx, &child.id, Some(&from)).await
}

/// Store the permission mode the user picked for a chat. No role takes it away again. `None`: the chat has no rules of its
/// own and follows the global ones.
async fn choose_permissions(ctx: &UiCtx, id: &str, mode: AgentMode, rules: Option<AutoApprove>) -> Result<(), RpcError> {
    let _rules = lock_rules(ctx).await;
    set_rules_from(ctx, id, Some(&RulesFrom::User)).await?;
    Ok(ctx.deps.engine.set_permissions(id, mode, rules).await?)
}

/// Fields of a call this server does not know are refused where a misspelled one would change the meaning.
pub(crate) fn unknown_field(ctx: &UiCtx, k: &str) -> RpcError {
    let k: String = clean_label(k).chars().take(80).collect();
    RpcError::invalid(say(ctx, &format!("unknown field: {k}"), &format!("bilinmeyen alan: {k}"))).with_detail_code("unknown_field")
}

pub(crate) fn only_fields(ctx: &UiCtx, p: &Value, known: &[&str]) -> Result<(), RpcError> {
    let odd = p.as_object().and_then(|o| o.keys().find(|k| !known.contains(&k.as_str())));
    odd.map_or(Ok(()), |k| Err(unknown_field(ctx, k)))
}

/// `permissionMode` written another way (`permission_mode`, `permissionmode`, `permisionMode`): refused, or the caller
/// would believe the chat is guarded. Other unknown fields are left alone, the protocol has many this server ignores.
fn check_permission_field(ctx: &UiCtx, p: &Value) -> Result<(), RpcError> {
    let like = |k: &str| k.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase().starts_with("permi");
    let odd = p.as_object().and_then(|o| o.keys().find(|k| k.as_str() != "permissionMode" && like(k)));
    odd.map_or(Ok(()), |k| Err(unknown_field(ctx, k)))
}

/// A field of `sessions.create` with a value of the wrong type is refused: read as "not given" it would make a chat in
/// another folder, project or agent than the one asked for.
fn check_create_types(ctx: &UiCtx, p: &Value) -> Result<(), RpcError> {
    const TEXT: &[&str] = &["key", "idempotencyKey", "agentId", "projectId", "cwd", "workspaceDir", "parentSessionKey", "label", "displayName", "category", "message"];
    let wrong = TEXT
        .iter()
        .find(|k| p.get(**k).is_some_and(|v| !v.is_null() && !v.is_string()))
        .or_else(|| ["fork"].iter().find(|k| p.get(**k).is_some_and(|v| !v.is_null() && !v.is_boolean())));
    wrong.map_or(Ok(()), |k| {
        let msg = say(ctx, &format!("{k} has a value of the wrong type"), &format!("{k} türü yanlış bir değer içeriyor"));
        Err(RpcError::invalid(msg).with_detail_code(super::feat_channels::WRONG_TYPE))
    })
}

pub(crate) fn project_not_found(ctx: &UiCtx, id: &str) -> RpcError {
    let id: String = clean_label(id).chars().take(80).collect();
    RpcError::invalid(say(ctx, &format!("project not found: {id}"), &format!("Proje bulunamadı: {id}"))).with_detail_code("project_not_found")
}

/// The `projectId` of a call that makes a chat. One that is not registered (any more) is refused: the chat would be in no
/// project, without the project's role and perhaps in another folder.
pub(crate) async fn project_param(ctx: &UiCtx, p: &Value) -> Result<Option<String>, RpcError> {
    if p.get("projectId").is_some_and(|v| !v.is_null() && !v.is_string()) {
        let msg = say(ctx, "projectId has a value of the wrong type", "projectId türü yanlış bir değer içeriyor");
        return Err(RpcError::invalid(msg).with_detail_code(super::feat_channels::WRONG_TYPE));
    }
    let Some(id) = p_str(p, "projectId") else { return Ok(None) };
    if !ctx.deps.store.list_projects().await?.iter().any(|x| x.id == id) {
        return Err(project_not_found(ctx, id));
    }
    Ok(Some(id.to_string()))
}

/// The folder of a call that makes a chat (`cwd`, or `workspaceDir`), `None` when it names none: the chat is then in that of
/// its project. One that is not there is refused, that of the project as well: whose role the chat would have could not be
/// told, and all its tools would fail. Call it after [`project_param`].
pub(crate) async fn folder_param(ctx: &UiCtx, p: &Value) -> Result<Option<String>, RpcError> {
    let given = p_str(p, "cwd").or_else(|| p_str(p, "workspaceDir")).map(str::trim).filter(|c| !c.is_empty());
    let folder = match (given, p_str(p, "projectId")) {
        (Some(c), _) => std::path::PathBuf::from(c),
        (None, Some(id)) => match ctx.deps.store.list_projects().await?.into_iter().find(|x| x.id == id) {
            Some(project) => project.path,
            // removed at this moment
            None => return Err(project_not_found(ctx, id)),
        },
        (None, None) => return Ok(None),
    };
    if !tokio::fs::metadata(&folder).await.is_ok_and(|m| m.is_dir()) {
        let msg = say(ctx, "The project folder does not exist or is not a folder.", "Proje klasörü yok ya da bir klasör değil.");
        return Err(RpcError::invalid(msg).with_detail_code("folder_not_found"));
    }
    Ok(given.map(str::to_string))
}

/// Where a fork "from the last completed message" ends. While a run is active (`busy`) the question it answers is left
/// out with everything after it: in the fork nothing would answer it. `None`: nothing is completed yet.
fn last_completed(msgs: &[Message], busy: bool) -> Option<&Message> {
    let last = msgs.iter().rposition(|m| m.role == Role::Assistant || m.role == Role::User)?;
    let question = msgs.iter().rposition(|m| m.role == Role::User);
    match question {
        // the answer is there already, the run only has to end
        _ if !busy || (msgs[last].role == Role::Assistant && msgs[last].tool_calls().is_empty()) => Some(&msgs[last]),
        Some(q) => msgs[..q].last(),
        None => None,
    }
}

pub(crate) async fn create(ctx: &Arc<UiCtx>, p: &Value) -> Result<Reply, RpcError> {
    check_permission_field(ctx, p)?;
    check_create_types(ctx, p)?;
    // refuse a bad mode before anything is created: a half-made chat would stay in the list after the error
    let permissions = permission_mode_param(ctx, p)?;
    let store = &ctx.deps.store;
    let idem_key = p_str(p, "idempotencyKey").or_else(|| p_str(p, "key"));
    let fork = p_bool(p, "fork").unwrap_or(false);
    // idempotent creation: the check and the write of the key are one step, or two clicks make two chats
    let _create_guard = if idem_key.is_some() || fork { Some(create_lock().lock().await) } else { None };
    // the "fork from here" of the message menu numbers its forks the same way
    let _forking = if fork { Some(super::polymind_coding::FORKS.lock().await) } else { None };
    if let Some(k) = idem_key {
        if let Some(Value::String(id)) = store.kv_get(&format!("{KV_CREATE_IDEM}{k}")).await? {
            if let Some(meta) = store.get_session(&id).await? {
                // the same call again has the same mode; another one would be answered "ok" and not be set
                if permissions.as_ref().is_some_and(|(mode, aa)| meta.mode != *mode || meta.auto_approve.as_ref() != Some(aa)) {
                    let msg = say(
                        ctx,
                        "This chat exists already with another permission mode. Change the mode in the chat.",
                        "Bu sohbet başka bir izin moduyla zaten var. Modu sohbetin içinden değiştirin.",
                    );
                    return Err(RpcError::invalid(msg).with_detail_code("chat_exists_other_mode"));
                }
                let row = ctx.row_for(&meta).await;
                return Ok(json!({ "ok": true, "key": row["key"], "sessionId": row["sessionId"], "entry": row, "runStarted": false, "adopted": true }).into());
            }
        }
    }
    let project_id = project_param(ctx, p).await?;
    let agents = ctx.load_agents().await;
    let agent = sanitize_agent_id(p_str(p, "agentId").unwrap_or(MAIN_AGENT));
    let profile = if agent == MAIN_AGENT { None } else { ctx.find_profile(&agents, &agent) };
    if agent != MAIN_AGENT && profile.is_none() {
        return Err(RpcError::invalid(format!("unknown agent: {agent}")));
    }
    // a model the catalog does not know is refused now, not on the first message
    let target = match p.get("model") {
        None | Some(Value::Null) => None,
        Some(Value::String(m)) if m.trim().is_empty() => None,
        Some(Value::String(m)) => Some(patch_model_target(ctx, m).await?),
        Some(_) => return Err(RpcError::invalid(say(ctx, "model must be text", "model metin olmalı"))),
    };
    // a project folder that does not exist (or is a file) would give a chat whose tools all fail
    let cwd = folder_param(ctx, p).await?;
    let parent = match p_str(p, "parentSessionKey") {
        Some(k) => Some(ctx.resolve_session(k, None, false).await?),
        None => None,
    };
    if fork && parent.is_none() {
        return Err(RpcError::invalid(say(ctx, "A fork needs the chat it is made from.", "Çatal için kaynak sohbet belirtilmeli.")).with_detail_code("fork_needs_parent"));
    }
    // A delete of the parent (or of a chat above it) holds this lock until the chats are gone. Held here until the new
    // chat is announced: the delete then sees and announces it, or this call finds the parent gone.
    let (parent, parent_lock) = match parent {
        Some(par) => {
            let (par, lock) = lock_parent(ctx, &par.id, p_str(p, "parentSessionKey").unwrap_or_default()).await?;
            (Some(par), Some(lock))
        }
        None => (None, None),
    };
    let title = p_str(p, "label").or_else(|| p_str(p, "displayName")).map(|t| typed_label(ctx, t)).transpose()?.filter(|t| !t.is_empty());
    let category = p_str(p, "category").map(|c| typed_label(ctx, c)).transpose()?.filter(|c| !c.is_empty());
    let kind = match (&parent, p_u64(p, "spawnDepth")) {
        (Some(_), Some(d)) if d > 0 => Some(SessionKind::SubAgent),
        (Some(_), _) => Some(SessionKind::SubChat),
        _ => None,
    };
    super::feat_access::roles::settle_new_children(ctx);
    // "Fork" (session menu, /fork): a child chat that starts with a copy of the parent's history.
    let mut fork_name = None;
    let forked = if fork {
        match &parent {
            Some(par) => {
                let msgs = store.list_messages(&par.id).await?;
                // while a run is active, fork from the last completed message (not a half written answer)
                let cut = if p_str(p, "forkFrom") == Some("last-completed") { last_completed(&msgs, is_busy(ctx, &par.id)) } else { msgs.last() };
                match cut {
                    Some(m) => {
                        let auto_title = super::polymind_coding::fork_title(ctx, par).await;
                        let child = ctx.deps.engine.fork(&par.id, &m.id).await?;
                        let name = title.clone().unwrap_or(auto_title);
                        Some(ctx.deps.engine.update_session(&child.id, |c| c.title = name).await?.0)
                    }
                    // nothing to copy yet: still named as a fork of its parent, not as one more "New chat"
                    None => {
                        fork_name = Some(super::polymind_coding::fork_title(ctx, par).await);
                        None
                    }
                }
            }
            None => None,
        }
    } else {
        None
    };
    // a fork is the same chat again, also when there is no message to copy yet
    let original = parent.as_ref().filter(|_| fork);
    let meta = match forked {
        Some(child) => child,
        None => ctx
        .deps
        .engine
        .create_session(CreateSessionArgs {
            project_id,
            parent_id: parent.as_ref().map(|m| m.id.clone()),
            title: title.or(fork_name),
            kind,
            target: target.or_else(|| profile.filter(|_| original.is_none()).map(|a| a.target.clone())),
            agent_profile_id: match original {
                Some(o) => o.agent_profile_id.clone(),
                None => profile.map(|a| a.id.clone()),
            },
            compare_models: original.map(|o| o.compare_models.clone()).unwrap_or_default(),
            cwd,
            ..Default::default()
        })
        .await?,
    };
    // (a chat with a parent has the rules that count now already, see `roles::settle_new_children`)
    if let Some((mode, aa)) = permissions {
        choose_permissions(ctx, &meta.id, mode, Some(aa)).await?;
    }
    super::feat_access::roles::apply_to_new_session(ctx, &meta.id).await;
    if let Some(c) = category {
        store.kv_set(&format!("{KV_CAT}{}", meta.id), &json!(c)).await?;
    }
    if let Some(k) = idem_key {
        store.kv_set(&format!("{KV_CREATE_IDEM}{k}"), &json!(meta.id)).await?;
    }
    drop(_create_guard);
    let meta = store.get_session(&meta.id).await?.unwrap_or(meta);
    ctx.emit_session_changed(&meta, "created").await;
    drop(parent_lock);
    let row = row_with_category(ctx, &meta, &agents, parent_key_of(ctx, &meta, &agents).await).await;
    let mut out = json!({ "ok": true, "key": row["key"], "sessionId": row["sessionId"], "entry": row, "runStarted": false });
    let message = p.get("message").and_then(Value::as_str).unwrap_or_default().to_string();
    let attachments = p.get("attachments").and_then(Value::as_array).cloned().unwrap_or_default();
    if !message.trim().is_empty() || !attachments.is_empty() {
        let run_id = new_id();
        let req = SendRequest {
            run_id: run_id.clone(),
            message,
            attachments,
            queue_mode: None,
            require_idle: false,
            mentions: p
                .get("mentions")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(|m| m.as_str().map(str::to_string).or_else(|| p_str(m, "handle").map(str::to_string))).collect())
                .unwrap_or_default(),
        };
        match send_message(ctx, &meta, req, true).await {
            Ok(_) => {
                out["runStarted"] = json!(true);
                out["runId"] = json!(run_id);
                return Ok(Reply { payload: out, release: Some(run_id) });
            }
            Err(e) => {
                out["runError"] = json!({ "code": e.code, "message": e.message });
                // `details.code` lets the UI word it, as for a refused `chat.send`
                if let Some(d) = e.details {
                    out["runError"]["details"] = d;
                }
            }
        }
    }
    Ok(out.into())
}

/// The parent of a chat that is about to be made, as it is stored now, with its send lock. While the lock is held no
/// delete takes the parent away. `key` is what the caller named it by.
pub(crate) async fn lock_parent(ctx: &UiCtx, id: &str, key: &str) -> Result<(SessionMeta, tokio::sync::OwnedMutexGuard<()>), RpcError> {
    let lock = session_lock(ctx, id).lock_owned().await;
    let meta = ctx.deps.store.get_session(id).await?.ok_or_else(|| crate::ctx::session_not_found(key))?;
    Ok((meta, lock))
}

/// `sessions.patch {archived: true}` on the Main session.
fn main_archive_refused(turkish: bool) -> RpcError {
    let msg = if turkish { "Ana oturum arşivlenemez." } else { "The Main session cannot be archived." };
    RpcError::invalid(msg).with_detail_code("main_session_protected")
}

/// `sessions.delete` on the Main session.
fn main_delete_refused(turkish: bool) -> RpcError {
    let msg = if turkish { "Ana oturum silinemez. Boşaltmak için sıfırlayın." } else { "The Main session cannot be deleted. Reset it to clear it." };
    RpcError::invalid(msg).with_detail_code("main_session_not_deletable")
}

pub(crate) async fn patch(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let key = p_str(p, "key").ok_or_else(|| RpcError::invalid("key required"))?;
    let store = &ctx.deps.store;
    check_permission_field(ctx, p)?;
    // checked first, so a refused mode does not leave the rest of the patch half applied
    let permissions = match permission_mode_param(ctx, p)? {
        Some((mode, rules)) => Some((mode, Some(rules))),
        // "Agent default" in the permission picker: back to the global rules, and out of Plan mode, which is no default
        None if p_has(p, "permissionMode") => Some((AgentMode::Act, None)),
        None => None,
    };
    let meta = ctx.resolve_session(key, p_str(p, "agentId"), true).await?;
    // The pinned Main session is where new work lands: archiving it would hide it. Refused before anything changes.
    if p_bool(p, "archived") == Some(true) && ctx.is_main(&meta.id) {
        return Err(main_archive_refused(crate::translate::prefers_turkish(ctx)));
    }
    let label = p.get("label").and_then(Value::as_str).map(|l| typed_label(ctx, l)).transpose()?;
    let category = p.get("category").and_then(Value::as_str).map(|c| typed_label(ctx, c)).transpose()?;
    let target = match p.get("model") {
        None => None,
        // null / "" = back to the default; anything else must name a model (a number or a typo is refused, not
        // silently turned into the default)
        Some(Value::Null) => Some(patch_model_target(ctx, "").await?),
        Some(Value::String(m)) => Some(patch_model_target(ctx, m).await?),
        Some(_) => return Err(RpcError::invalid(say(ctx, "model must be text", "model metin olmalı"))),
    };
    // Everything is checked: change only the named fields of the record as it is now. Another window or the running
    // reply may have changed the others since it was read, and a chat deleted meanwhile must not come back.
    let (archived, pinned) = (p_bool(p, "archived"), p_bool(p, "pinned"));
    ctx.deps
        .engine
        .update_session(&meta.id, |m| {
            if let Some(t) = label.filter(|t| !t.is_empty() && *t != m.title) {
                m.title = t;
                m.updated_at = now();
            }
            if let Some(a) = archived {
                m.archived = a;
            }
            if let Some(pin) = pinned {
                m.pinned = pin;
            }
            if let Some(t) = target {
                m.target = t;
            }
        })
        .await?;
    if let Some((mode, aa)) = permissions {
        choose_permissions(ctx, &meta.id, mode, aa).await?;
    }
    if p_has(p, "unread") || p_has(p, "category") {
        // kept apart from the record, and removed with the chat: not written for one that is gone
        let _rows = ctx.deps.engine.lock_session_rows().await;
        if store.get_session(&meta.id).await?.is_none() {
            return Err(crate::ctx::session_not_found(key));
        }
        if let Some(u) = p_bool(p, "unread") {
            ctx.set_unread(&meta.id, u).await;
        }
        if p_has(p, "category") {
            let kv = format!("{KV_CAT}{}", meta.id);
            match category.filter(|s| !s.is_empty()) {
                Some(c) => store.kv_set(&kv, &json!(c)).await?,
                None => store.kv_delete(&kv).await?,
            }
        }
    }
    // the row every window gets is the one stored now, with what the other window changed in the meantime
    let meta = store.get_session(&meta.id).await?.ok_or_else(|| crate::ctx::session_not_found(key))?;
    let agents = ctx.load_agents().await;
    let row = row_with_category(ctx, &meta, &agents, parent_key_of(ctx, &meta, &agents).await).await;
    ctx.emit_session_row(&meta, &row, "patch");
    Ok(json!({
        "ok": true,
        "path": "polymind.db",
        "key": row["key"],
        "entry": row,
        "resolved": {
            "modelProvider": row["modelProvider"],
            "model": row["model"],
            "thinkingLevel": "off",
            "thinkingLevels": [{ "id": "off", "label": "Off" }],
        },
    }))
}

pub(crate) async fn delete(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let key = p_str(p, "key").ok_or_else(|| RpcError::invalid("key required"))?;
    let meta = match ctx.resolve_session(key, p_str(p, "agentId"), false).await {
        Ok(m) => m,
        Err(_) => return Ok(json!({ "ok": true, "key": key, "deleted": false, "archived": [] })),
    };
    // The pinned Main session (and every fork under it) is not one click away from being gone.
    if ctx.is_main(&meta.id) {
        return Err(main_delete_refused(crate::translate::prefers_turkish(ctx)));
    }
    let agents = ctx.load_agents().await;
    let canonical = ctx.key_of(&meta, &agents);
    let agent = ctx.agent_id_of(&meta, &agents);
    // The store deletes the chats under this one too: stop their runs and drop their state as well, or a running
    // sub-chat keeps writing into a chat that no longer exists and the list keeps showing it.
    // `_locks`: held until the chats are gone, so nothing starts a run in them meanwhile. `rows`: no other window changes
    // a record or adds a chat meanwhile, it would write the deleted chat back.
    let mut tries = 0;
    let (kids, _locks, rows) = loop {
        let ids: Vec<String> = std::iter::once(meta.id.clone()).chain(descendants(ctx, &meta.id).await.into_iter().map(|k| k.id)).collect();
        let locks = stop_and_wait(ctx, &ids).await;
        let rows = ctx.deps.engine.lock_session_rows().await;
        // A fork or sub-chat may have been made while this waited. Start again with it in the list: taking its lock on
        // top of the held ones could block against another delete.
        let kids = descendants(ctx, &meta.id).await;
        if tries >= MAX_DELETE_TRIES || kids.iter().all(|k| ids.contains(&k.id)) {
            break (kids, locks, rows);
        }
        tries += 1;
    };
    let kid_keys: Vec<(String, String)> = kids.iter().map(|k| (ctx.key_of(k, &agents), ctx.agent_id_of(k, &agents))).collect();
    // The chats deleted with this one, named, so the UI can say which forks and sub-chats went too. Nothing is kept
    // as an archived copy: `archived` stays empty and the UI must not promise one.
    let removed: Vec<Value> = kids.iter().zip(&kid_keys).map(|(k, (key, _))| json!({ "key": key, "title": ctx.shown_title(k, crate::translate::prefers_turkish(ctx)), "parentSessionId": k.parent_id })).collect();
    ctx.deps.store.delete_session(&meta.id).await?;
    for s in std::iter::once(&meta).chain(kids.iter()) {
        for kv in [format!("{KV_CAT}{}", s.id), format!("{}{}", crate::ctx::KV_UNREAD, s.id), format!("{}{}", crate::ctx::KV_EPOCH, s.id), format!("ide/reviewed/{}", s.id)] {
            let _ = ctx.deps.store.kv_delete(&kv).await;
        }
        forget_chat(ctx, &s.id).await;
        ctx.set_unread(&s.id, false).await;
        crate::ctx::lk(&ctx.status).remove(&s.id);
        crate::ctx::lk(&ctx.seq).remove(&s.id);
        crate::ctx::lk(&ctx.send_locks).remove(&s.id);
    }
    drop(rows);
    for (key, kid_agent) in kid_keys {
        ctx.emit_event("sessions.changed", json!({ "sessionKey": key, "agentId": kid_agent, "reason": "delete", "ts": now() }));
    }
    ctx.emit_event("sessions.changed", json!({ "sessionKey": canonical, "agentId": agent, "reason": "delete", "ts": now() }));
    Ok(json!({ "ok": true, "key": canonical, "deleted": true, "archived": [], "removedChildren": removed }))
}

/// Every chat under `id` at any depth (forks, sub-chats, sub-agent runs). Cycle-safe.
async fn descendants(ctx: &UiCtx, id: &str) -> Vec<SessionMeta> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::from([id.to_string()]);
    let mut queue = vec![id.to_string()];
    while let Some(pid) = queue.pop() {
        for c in ctx.deps.store.child_sessions(&pid).await.unwrap_or_default() {
            if seen.insert(c.id.clone()) {
                queue.push(c.id.clone());
                out.push(c);
            }
        }
    }
    out
}

/// Clear the transcript and rotate the wire `sessionId`.
/// (Workaround for the missing `Store::clear_messages`: delete + re-insert the session row. `delete_session` also
/// deletes child chats, so forks and sub-chats are detached first and re-attached afterwards: a reset only clears
/// this chat's own transcript.)
pub(crate) async fn reset(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let key = p_str(p, "key").ok_or_else(|| RpcError::invalid("key required"))?;
    let meta = ctx.resolve_session(key, p_str(p, "agentId"), true).await?;
    let _locks = stop_and_wait(ctx, std::slice::from_ref(&meta.id)).await;
    let store = &ctx.deps.store;
    // Read again with the records locked: the stopped reply (its token counts) or another window (a new name) may have
    // changed the row, and nothing may change it between here and the write below.
    let rows = ctx.deps.engine.lock_session_rows().await;
    let meta = store.get_session(&meta.id).await?.ok_or_else(|| crate::ctx::session_not_found(key))?;
    let children = store.child_sessions(&meta.id).await?;
    for (i, c) in children.iter().enumerate() {
        let mut detached = c.clone();
        detached.parent_id = None;
        if let Err(e) = store.upsert_session(&detached).await {
            for done in &children[..i] {
                let _ = store.upsert_session(done).await;
            }
            return Err(e.into());
        }
    }
    if let Err(e) = store.delete_session(&meta.id).await {
        // re-attach when the delete failed, so a failed reset never orphans the child chats
        for c in &children {
            let _ = store.upsert_session(c).await;
        }
        return Err(e.into());
    }
    // the chat row comes back before its children are re-attached: a failure there loses no chat
    let mut fresh = meta.clone();
    fresh.updated_at = now();
    fresh.total_tokens = 0;
    fresh.cost_usd = 0.0;
    store.upsert_session(&fresh).await?;
    for c in &children {
        store.upsert_session(c).await?;
    }
    drop(rows);
    let _ = store.kv_delete(&format!("engine:summary:{}", meta.id)).await;
    ctx.bump_epoch(&meta.id).await;
    crate::ctx::lk(&ctx.status).remove(&meta.id);
    crate::ctx::lk(&ctx.seq).remove(&meta.id);
    let agents = ctx.load_agents().await;
    let row = row_with_category(ctx, &fresh, &agents, parent_key_of(ctx, &fresh, &agents).await).await;
    ctx.emit_session_row(&fresh, &row, p_str(p, "reason").unwrap_or("reset"));
    Ok(json!({
        "ok": true,
        "key": row["key"],
        "entry": row,
        "resolved": { "modelProvider": row["modelProvider"], "model": row["model"], "thinkingLevel": "off" },
    }))
}

pub(crate) async fn resolve(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let agents = ctx.load_agents().await;
    let tr = crate::translate::prefers_turkish(ctx);
    let found = |m: &SessionMeta| {
        let key = ctx.key_of(m, &agents);
        json!({ "ok": true, "key": key, "agentId": ctx.agent_id_of(m, &agents), "displayName": ctx.shown_title(m, tr) })
    };
    let key = p_str(p, "key").or_else(|| p.get("reference").and_then(|r| p_str(r, "key")));
    if let Some(k) = key {
        if let Ok(m) = ctx.resolve_session(k, p_str(p, "agentId"), true).await {
            return Ok(found(&m));
        }
    }
    let all = ctx.deps.store.list_sessions(None, true).await?;
    if let Some(sid) = p_str(p, "sessionId") {
        let base = from_dashed(sid);
        if let Some(m) = all.iter().find(|m| m.id == base || ctx.wire_session_id(&m.id) == sid) {
            return Ok(found(m));
        }
    }
    if let Some(short) = p_str(p, "shortId") {
        let short = short.to_lowercase().replace('-', "");
        // an empty prefix ("-") would match every chat
        let hits: Vec<&SessionMeta> = if short.is_empty() { Vec::new() } else { all.iter().filter(|m| m.id.starts_with(&short)).collect() };
        match hits.len() {
            1 => return Ok(found(hits[0])),
            n if n > 1 => {
                let c: Vec<Value> = hits.iter().map(|m| json!({ "key": ctx.key_of(m, &agents), "agentId": ctx.agent_id_of(m, &agents), "displayName": ctx.shown_title(m, tr) })).collect();
                return Ok(json!({ "ok": false, "candidates": c }));
            }
            _ => {}
        }
    }
    if let Some(label) = p_str(p, "label") {
        let hits: Vec<&SessionMeta> = all.iter().filter(|m| m.title == label || ctx.shown_title(m, tr) == label).collect();
        if hits.len() == 1 {
            return Ok(found(hits[0]));
        }
    }
    Ok(json!({ "ok": false }))
}

// ------------------------------------------------------------------ groups

#[derive(Default)]
struct Groups {
    names: Vec<String>,
    section_order: Vec<String>,
}

/// Group edits read, change and write back one stored list: two at once must not lose one of them.
fn groups_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

async fn load_groups(ctx: &UiCtx) -> Groups {
    let v = ctx.deps.store.kv_get(KV_GROUPS).await.ok().flatten().unwrap_or(Value::Null);
    let strs = |k: &str| -> Vec<String> { v.get(k).and_then(Value::as_array).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default() };
    Groups { names: strs("names"), section_order: strs("sectionOrder") }
}

async fn save_groups(ctx: &UiCtx, g: &Groups) -> Result<(), RpcError> {
    ctx.deps.store.kv_set(KV_GROUPS, &json!({ "names": g.names, "sectionOrder": g.section_order })).await?;
    Ok(())
}

fn groups_value(g: &Groups) -> Value {
    let groups: Vec<Value> = g.names.iter().enumerate().map(|(i, n)| json!({ "name": n, "position": i })).collect();
    let mut v = json!({ "ok": true, "groups": groups });
    if !g.section_order.is_empty() {
        v["sectionOrder"] = json!(g.section_order);
    }
    v
}

pub(crate) async fn groups_list(ctx: &Arc<UiCtx>) -> RpcResult {
    let g = load_groups(ctx).await;
    let mut v = groups_value(&g);
    v.as_object_mut().map(|o| o.remove("ok"));
    Ok(v)
}

/// Cleaned (see [`clean_label`]), non-empty, first occurrence kept (renaming a group onto an existing name merges
/// the two), at most [`MAX_GROUPS`].
fn clean_names(names: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(names.len().min(MAX_GROUPS));
    for n in names {
        let n = clean_label(&n);
        if !n.is_empty() && !out.contains(&n) {
            out.push(n);
            if out.len() >= MAX_GROUPS {
                break;
            }
        }
    }
    out
}

fn group_name(ctx: &UiCtx, p: &Value, field: &str) -> Result<String, RpcError> {
    let name = p_str(p, field).map(|n| typed_label(ctx, n)).transpose()?.filter(|n| !n.is_empty());
    name.ok_or_else(|| RpcError::invalid(format!("{field} required")))
}

/// Whether a stored group is the one a request names: as stored, or by its cleaned name. A group saved by an older
/// version may have a name [`clean_label`] would empty, and must still be removable.
fn names_group(p: &Value) -> Result<impl Fn(&str) -> bool, RpcError> {
    let raw = p_str(p, "name").filter(|n| !n.trim().is_empty()).ok_or_else(|| RpcError::invalid("name required"))?.to_string();
    let clean = clean_label(&raw);
    Ok(move |n: &str| n == raw || (!clean.is_empty() && n == clean))
}

/// A list param that must be a list of text when present (a string or a number would otherwise read as "empty"
/// and wipe the stored list).
fn str_list_param(p: &Value, k: &str) -> Result<Option<Vec<String>>, RpcError> {
    match p.get(k) {
        None => Ok(None),
        Some(Value::Array(a)) if a.iter().all(Value::is_string) => Ok(Some(a.iter().filter_map(Value::as_str).map(str::to_string).collect())),
        Some(_) => Err(RpcError::invalid(format!("{k} must be a list of names"))),
    }
}

pub(crate) async fn groups_create(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let name = group_name(ctx, p, "name")?;
    let _guard = groups_lock().lock().await;
    let mut g = load_groups(ctx).await;
    if !g.names.contains(&name) {
        g.names.push(name);
    }
    save_groups(ctx, &g).await?;
    ctx.emit_event("sessions.changed", json!({ "reason": "groups", "ts": now() }));
    Ok(groups_value(&g))
}

pub(crate) async fn groups_rename(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let is_named = names_group(p)?;
    let to = group_name(ctx, p, "to")?;
    let _guard = groups_lock().lock().await;
    let mut g = load_groups(ctx).await;
    for n in &mut g.names {
        if is_named(n) {
            *n = to.clone();
        }
    }
    g.names = clean_names(std::mem::take(&mut g.names));
    for (k, v) in ctx.deps.store.kv_list(KV_CAT).await? {
        if v.as_str().is_some_and(&is_named) {
            ctx.deps.store.kv_set(&k, &json!(to)).await?;
        }
    }
    save_groups(ctx, &g).await?;
    ctx.emit_event("sessions.changed", json!({ "reason": "groups", "ts": now() }));
    Ok(groups_value(&g))
}

pub(crate) async fn groups_delete(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let is_named = names_group(p)?;
    let _guard = groups_lock().lock().await;
    let mut g = load_groups(ctx).await;
    g.names.retain(|n| !is_named(n));
    for (k, v) in ctx.deps.store.kv_list(KV_CAT).await? {
        if v.as_str().is_some_and(&is_named) {
            ctx.deps.store.kv_delete(&k).await?;
        }
    }
    save_groups(ctx, &g).await?;
    ctx.emit_event("sessions.changed", json!({ "reason": "groups", "ts": now() }));
    Ok(groups_value(&g))
}

pub(crate) async fn groups_put(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    // checked before anything is changed: a wrong type must not wipe the groups
    let names = str_list_param(p, "names")?;
    let order = str_list_param(p, "sectionOrder")?;
    let _guard = groups_lock().lock().await;
    let mut g = load_groups(ctx).await;
    if let Some(n) = names {
        g.names = clean_names(n);
    }
    if let Some(o) = order {
        g.section_order = clean_names(o);
    }
    save_groups(ctx, &g).await?;
    ctx.emit_event("sessions.changed", json!({ "reason": "groups", "ts": now() }));
    Ok(groups_value(&g))
}

/// The model of a `sessions.patch`: empty = the default, `@alias`, `auto` / `free` / `fast`, `preset/<slug>` or
/// `provider/model`. A `provider/model` the catalog does not know is refused (it would only fail on the next message).
async fn patch_model_target(ctx: &Arc<UiCtx>, raw: &str) -> Result<RouteTarget, RpcError> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(ctx.deps.engine.config().default_target);
    }
    if let Some(handle) = raw.strip_prefix('@') {
        let cfg = ctx.deps.engine.config();
        return cfg
            .aliases
            .iter()
            .find(|a| a.handle.trim_start_matches('@').eq_ignore_ascii_case(handle))
            .map(|a| a.target.clone())
            .ok_or_else(|| RpcError::invalid(format!("unknown alias '@{handle}'")));
    }
    match raw.to_ascii_lowercase().as_str() {
        "free" => return Ok(RouteTarget::Auto { tags: vec!["free".into()] }),
        "fast" => return Ok(RouteTarget::Auto { tags: vec!["free".into(), "fast".into()] }),
        _ => {}
    }
    let Some(target) = parse_target(raw) else {
        return Err(RpcError::invalid(say(
            ctx,
            &format!("unknown model '{}' (pick one from the model list or use provider/model)", clean_label(raw)),
            &format!("bilinmeyen model '{}' (listeden bir model seçin ya da sağlayıcı/model yazın)", clean_label(raw)),
        ))
        .with_detail_code("unknown_model"));
    };
    if let RouteTarget::Model { model, .. } = &target {
        let known = ctx.deps.router.list_models().await;
        // an empty list means the catalog is not loaded yet: do not refuse on that
        if !known.is_empty() && !known.iter().any(|m| m.model_ref() == *model) {
            return Err(RpcError::invalid(say(
                ctx,
                &format!("unknown model '{}' (pick one from the model list or use provider/model)", clean_label(raw)),
                &format!("bilinmeyen model '{}' (listeden bir model seçin ya da sağlayıcı/model yazın)", clean_label(raw)),
            ))
            .with_detail_code("unknown_model"));
        }
    }
    Ok(target)
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_completed_message_during_a_run() {
        let call = ContentPart::ToolCall { id: "c".into(), name: "bash".into(), arguments: json!({}) };
        let (q, a, half) = (Message::user_text("q"), Message::assistant_text("a"), Message::new(Role::Assistant, vec![call]));
        let end = |msgs: &[&Message], busy| {
            let msgs: Vec<Message> = msgs.iter().map(|m| (*m).clone()).collect();
            last_completed(&msgs, busy).map(|m| msgs.iter().position(|x| std::ptr::eq(x, m)).unwrap())
        };
        assert_eq!(end(&[&q, &a, &q], true), Some(1));
        assert_eq!(end(&[&q, &a, &q, &half], true), Some(1));
        assert_eq!(end(&[&q, &a, &q, &half, &a], true), Some(4), "answered, the run is about to end");
        assert_eq!(end(&[&q], true), None);
        assert_eq!(end(&[], true), None);
        // no run: the open question comes along with its mark
        assert_eq!(end(&[&q, &a, &q], false), Some(2));
    }

    #[test]
    fn snippets_match_turkish_case_and_stay_aligned() {
        assert_eq!(fold_with("İSTANBUL", false).0, "istanbul", "the dotted capital folds to a plain i");
        let text = format!("{}İstanbul'a gittik", "İ".repeat(100));
        let s = snippet_for(&text, "istanbul").expect("match");
        assert!(s.contains("İstanbul'a gittik"), "{s}");
        assert!(s.starts_with('…') && !s.ends_with('…'), "{s}");
        // a match at the very end, multi-byte text around it, never panics
        assert_eq!(snippet_for("çok güzel ğ", "Ğ").as_deref(), Some("çok güzel ğ"));
        assert!(snippet_for("  ", "x").is_none(), "no text, no hit");
    }

    #[test]
    fn snippets_follow_the_index_without_accents_and_by_word() {
        let filler = "x".repeat(200);
        // the search index ignores accents: "gunes" finds "Güneş", and so must the snippet
        let s = snippet_for(&format!("{filler} bugün Güneş açtı"), "gunes").unwrap();
        assert!(s.contains("Güneş açtı"), "{s}");
        // decomposed text (u + combining diaeresis) too
        let s = snippet_for(&format!("{filler} Gu\u{308}nes"), "günes").unwrap();
        assert!(s.contains("Gu\u{308}nes"), "{s}");
        // words in another order than typed: the snippet shows the longest word
        let s = snippet_for(&format!("{filler} the build passed on linux {filler}"), "linux build").unwrap();
        assert!(s.contains("linux"), "{s}");
        // a hit whose shown text has none of the words (the match was in an attachment): the start of the message
        let s = snippet_for(&format!("look at this file\r\n{filler}"), "zebra").unwrap();
        assert!(s.starts_with("look at this file  x") && s.ends_with('…'), "{s}");
        assert!(loose_contains("Şirket Planı", "sirket plani"));
        assert!(loose_contains("İSTANBUL notları", "istanbul"));
        assert!(!loose_contains("Ankara", "izmir"));
    }

    #[test]
    fn group_names_are_trimmed_and_unique() {
        let n = clean_names(vec!["Work".into(), " Work ".into(), "".into(), "Home".into(), "Work".into()]);
        assert_eq!(n, vec!["Work".to_string(), "Home".to_string()]);
        let many: Vec<String> = (0..5000).map(|i| format!("g{i}")).collect();
        assert_eq!(clean_names(many).len(), MAX_GROUPS);
    }

    #[test]
    fn labels_are_one_clean_line() {
        assert_eq!(clean_label("\u{202E}gnp.exe\u{202C} RTL spoof"), "gnp.exe RTL spoof");
        assert_eq!(clean_label("a\0b\nc\u{2066}d\u{2069}"), "ab cd");
        assert_eq!(clean_label("   "), "");
        assert_eq!(clean_label("\u{200B}\u{2060}\u{3164}"), "", "nothing anybody can see");
        assert_eq!(clean_label("\u{301}\u{301}"), "", "an accent without a letter");
        assert_eq!(clean_label("Aile 👨\u{200D}👩\u{200D}👧"), "Aile 👨\u{200D}👩\u{200D}👧", "joined emoji stay whole");
        let long = "ş".repeat(10_000);
        assert_eq!(clean_label(&long).chars().count(), MAX_LABEL_CHARS);
        // ordinary right-to-left text stays as it is
        assert_eq!(clean_label("שלום עולם"), "שלום עולם");
    }

    #[test]
    fn list_params_must_be_lists() {
        assert!(str_list_param(&json!({ "names": "abc" }), "names").is_err());
        assert!(str_list_param(&json!({ "names": [1, 2] }), "names").is_err());
        assert!(str_list_param(&json!({ "names": null }), "names").is_err());
        assert_eq!(str_list_param(&json!({}), "names").unwrap(), None);
        assert_eq!(str_list_param(&json!({ "names": ["a"] }), "names").unwrap(), Some(vec!["a".to_string()]));
    }
}
