//! users.* (single local profile + server-side preferences) and projects.*.

use std::path::PathBuf;
use std::sync::Arc;

use pm_types::*;
use serde_json::{json, Map, Value};

use crate::ctx::{UiCtx, KV_PREFS};
use crate::wire::*;

const PROFILE_ID: &str = "local";
const PREFS_LIMIT: usize = 256;
const PREF_KEY_MAX: usize = 200;
/// One preference value, serialized (layouts and pinned lists are small; this keeps a runaway client from filling the store).
const PREF_VALUE_MAX: usize = 256 * 1024;

const KV_DISPLAY_NAME: &str = "polymind/display-name";
/// Project names show in the sidebar and the project picker.
const PROJECT_NAME_MAX: usize = 120;

const DISPLAY_NAME_MAX: usize = 80;

/// The text in the language of the screen that sent the request (`tr`) or in English.
fn say(tr: bool, en_text: impl Into<String>, tr_text: impl Into<String>) -> String {
    if tr { tr_text.into() } else { en_text.into() }
}

/// Characters a new file, branch or tool name may not hold (names of people, devices and projects follow the stricter
/// `pm_remote_proto::names`): control characters and line breaks, text-direction marks and overrides (a name
/// with them can read as another one) and invisible spaces. The two joiners (U+200C, U+200D) stay allowed: emoji
/// sequences and some scripts need them.
pub(crate) fn hidden_name_char(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{00AD}' | '\u{061C}' | '\u{180E}' | '\u{200B}' | '\u{200E}' | '\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FEFF}')
}

pub(crate) const HIDDEN_CHARS_CODE: &str = "name_hidden_chars";

pub(crate) fn hidden_chars_error(tr: bool) -> RpcError {
    RpcError::invalid(say(
        tr,
        "The name contains line breaks or invisible characters. Type it again without them.",
        "Adda satır sonu ya da görünmeyen karakterler var. Adı bunlar olmadan yeniden yazın.",
    ))
    .with_detail_code(HIDDEN_CHARS_CODE)
}

/// `s` folded so that two names that differ only by letter case compare equal, also in Turkish: the four letters
/// `I`, `ı`, `İ` and `i` count as one (`İSTANBUL IŞIK` = `istanbul ışık`).
pub(crate) fn name_key(s: &str) -> String {
    s.chars().flat_map(|c| if matches!(c, 'I' | '\u{130}' | '\u{131}') { 'i' } else { c }.to_lowercase()).collect()
}

/// A name as typed: trimmed, at most `max` characters, nothing hidden. `None` = no name.
fn typed_name(raw: Option<&str>, max: usize, tr: bool) -> Result<Option<String>, RpcError> {
    let Some(n) = raw.map(str::trim).filter(|n| !n.is_empty()) else { return Ok(None) };
    if n.chars().count() > max {
        return Err(RpcError::invalid(say(tr, format!("The name is too long ({max} characters at most)."), format!("Ad çok uzun (en çok {max} karakter).")))
            .with_details(json!({ "code": "name_too_long", "reason": "name_too_long", "limit": max })));
    }
    pm_remote_proto::names::valid_name(n, max).map(Some).ok_or_else(|| hidden_chars_error(tr))
}

/// The optional text parameter `k`: absent or null is `None`, anything that is not text is refused (a wrong type must
/// not be taken for "no value").
fn opt_text<'a>(p: &'a Value, k: &str, tr: bool) -> Result<Option<&'a str>, RpcError> {
    match p.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(_) => Err(wrong_type(k, tr, "text", "metin")),
    }
}

fn wrong_type(k: &str, tr: bool, en_kind: &str, tr_kind: &str) -> RpcError {
    RpcError::invalid(say(tr, format!("{k} must be {en_kind}"), format!("{k} bir {tr_kind} olmalı"))).with_detail_code("wrong_type")
}

fn project_not_found(id: &str, tr: bool) -> RpcError {
    let id: String = id.chars().filter(|c| !hidden_name_char(*c)).take(80).collect();
    RpcError::invalid(say(tr, format!("project not found: {id}"), format!("Proje bulunamadı: {id}"))).with_detail_code("project_not_found")
}

/// Two registrations of the same folder at once (two windows, a double click) must not create two projects, and a
/// rename must not bring back a project another window removes at the same moment.
fn register_lock() -> &'static tokio::sync::Mutex<()> {
    static L: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
    L.get_or_init(Default::default)
}

async fn profile(ctx: &Arc<UiCtx>) -> Value {
    let name = match ctx.deps.store.kv_get(KV_DISPLAY_NAME).await {
        Ok(Some(Value::String(s))) if !s.trim().is_empty() => Value::String(s),
        _ => Value::Null,
    };
    json!({
        "id": PROFILE_ID,
        "displayName": name,
        "avatarMime": Value::Null,
        "mergedInto": Value::Null,
        "createdAt": 1_766_000_000_000i64,
        "updatedAt": now(),
        "emails": [],
        "githubIdentity": Value::Null,
        "hasAvatar": false,
        "role": "owner",
        "effectiveRole": "owner",
        "roleSource": "default",
    })
}

pub(crate) async fn self_profile(ctx: &Arc<UiCtx>) -> RpcResult {
    Ok(json!({ "profile": profile(ctx).await }))
}

pub(crate) async fn list(ctx: &Arc<UiCtx>) -> RpcResult {
    Ok(json!({ "profiles": [profile(ctx).await] }))
}

/// Single local user: the name is kept in the settings store and shown in the sidebar and profile page.
pub(crate) async fn set_display_name(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let tr = crate::translate::prefers_turkish(ctx);
    // null or an empty text clears the name; a missing one is a mistake, not a wish to clear it
    if !p_has(p, "displayName") {
        return Err(RpcError::invalid("displayName required"));
    }
    let name = typed_name(opt_text(p, "displayName", tr)?, DISPLAY_NAME_MAX, tr)?;
    ctx.deps.store.kv_set(KV_DISPLAY_NAME, &json!(name)).await?;
    // the event the sidebar and the profile page of every window already re-read the profile on
    ctx.emit_event("sessions.changed", json!({ "reason": "profile-identity", "ts": now() }));
    Ok(json!({ "profile": profile(ctx).await }))
}

pub(crate) async fn prefs_get(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let wanted = p_str_list(p, "keys");
    let mut entries = Map::new();
    if wanted.is_empty() {
        for (k, v) in ctx.deps.store.kv_list(KV_PREFS).await? {
            if let Some(name) = k.strip_prefix(KV_PREFS) {
                entries.insert(name.to_string(), v);
            }
        }
    } else {
        for k in wanted {
            if let Some(v) = ctx.deps.store.kv_get(&format!("{KV_PREFS}{k}")).await? {
                entries.insert(k, v);
            }
        }
    }
    Ok(json!({ "status": "ok", "entries": entries }))
}

pub(crate) async fn prefs_set(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let _g = ctx.pref_lock.lock().await;
    let store = &ctx.deps.store;
    let tr = crate::translate::prefers_turkish(ctx);
    let object = |k: &str| match p.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(m)) => Ok(Some(m)),
        // a wrong type must not skip the conflict check or drop the values without a word
        Some(_) => Err(wrong_type(k, tr, "an object", "nesne")),
    };
    let entries = object("entries")?.cloned().unwrap_or_default();
    if let Some(expected) = object("expectedEntries")? {
        for (k, want) in expected {
            let cur = store.kv_get(&format!("{KV_PREFS}{k}")).await?.unwrap_or(Value::Null);
            if &cur != want {
                return Ok(json!({ "status": "conflict" }));
            }
        }
    }
    for (k, v) in &entries {
        if k.trim().is_empty() || k.len() > PREF_KEY_MAX {
            return Err(RpcError::invalid(format!("preference names must be 1..{PREF_KEY_MAX} characters")));
        }
        if serde_json::to_string(v).map(|s| s.len()).unwrap_or(usize::MAX) > PREF_VALUE_MAX {
            return Err(RpcError::invalid(format!("preference '{k}' is too large")));
        }
    }
    let present: std::collections::HashSet<String> = store.kv_list(KV_PREFS).await?.into_iter().map(|(k, _)| k).collect();
    let existing = present.len();
    // Count what the store holds after this call: removals free room for additions in the same call.
    let after = existing + entries.iter().filter(|(k, v)| !v.is_null() && !present.contains(&format!("{KV_PREFS}{k}"))).count()
        - entries.iter().filter(|(k, v)| v.is_null() && present.contains(&format!("{KV_PREFS}{k}"))).count();
    if after > PREFS_LIMIT && after > existing {
        return Err(RpcError::invalid("too many preferences").with_details(json!({ "code": "USER_PREFS_LIMIT_EXCEEDED", "limit": PREFS_LIMIT, "currentCount": existing })));
    }
    let mut keys = Vec::new();
    for (k, v) in entries {
        let kv = format!("{KV_PREFS}{k}");
        if v.is_null() {
            store.kv_delete(&kv).await?;
        } else {
            store.kv_set(&kv, &v).await?;
        }
        keys.push(k);
    }
    ctx.emit_event("users.prefs.changed", json!({ "profileId": PROFILE_ID, "keys": keys }));
    Ok(json!({ "status": "ok" }))
}

// ---------------------------------------------------------------- projects

fn project_record(pr: &Project) -> Value {
    json!({
        "id": pr.id,
        "displayName": pr.name,
        "repoRoot": pr.path.display().to_string(),
        "source": "registered",
    })
}

/// Projects changed (added, renamed, removed): every window re-reads, as after a change of the chat groups.
fn projects_changed(ctx: &UiCtx) {
    ctx.emit_event("sessions.changed", json!({ "reason": "projects", "ts": now() }));
}

/// Windows `\\?\C:\x` -> `C:\x`.
pub(crate) fn clean_path(p: PathBuf) -> PathBuf {
    let s = p.display().to_string();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC\\") => PathBuf::from(rest),
        _ => p,
    }
}

pub(crate) async fn projects_list(ctx: &Arc<UiCtx>) -> RpcResult {
    let mut projects = ctx.deps.store.list_projects().await?;
    projects.sort_by_key(|p| std::cmp::Reverse(p.last_opened_at.unwrap_or(p.created_at)));
    let recents: Vec<Value> = projects.iter().take(8).map(|p| json!({ "kind": "project", "projectId": p.id, "displayName": p.name })).collect();
    Ok(json!({ "projects": projects.iter().map(project_record).collect::<Vec<_>>(), "recents": recents }))
}

/// Whether two paths name the same folder on disk. Equal text is the same folder; otherwise both must exist and be
/// one directory (same device and inode on Unix, same resolved path ignoring letter case on Windows).
fn same_folder(a: &std::path::Path, b: &std::path::Path) -> bool {
    if a == b {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        match (std::fs::metadata(a), std::fs::metadata(b)) {
            (Ok(x), Ok(y)) => x.is_dir() && y.is_dir() && x.dev() == y.dev() && x.ino() == y.ino(),
            _ => false,
        }
    }
    #[cfg(not(unix))]
    {
        match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
            (Ok(x), Ok(y)) => x.to_string_lossy().to_lowercase() == y.to_string_lossy().to_lowercase(),
            _ => false,
        }
    }
}

pub(crate) async fn projects_register(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let path = p_str(p, "path").map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| RpcError::invalid("path required"))?.to_string();
    let tr = crate::translate::prefers_turkish(ctx);
    let given_name = typed_name(opt_text(p, "name", tr)?, PROJECT_NAME_MAX, tr)?;
    let canon = tokio::task::spawn_blocking(move || std::fs::canonicalize(&path).map(clean_path))
        .await
        .map_err(|e| RpcError::invalid(e.to_string()))?
        .map_err(|e| RpcError::invalid(format!("cannot open folder: {e}")))?;
    if !canon.is_dir() {
        return Err(RpcError::invalid("path is not a directory"));
    }
    let _g = register_lock().lock().await;
    let existing = ctx.deps.store.list_projects().await?;
    // The same folder written another way (letter case on macOS / Windows, a symlink, a stored path from an older
    // build) is the same project: compared by the folder itself, not by the text of the path.
    let found = {
        let canon = canon.clone();
        let stored: Vec<(usize, PathBuf)> = existing.iter().enumerate().map(|(i, x)| (i, x.path.clone())).collect();
        tokio::task::spawn_blocking(move || stored.into_iter().find(|(_, p)| same_folder(p, &canon)).map(|(i, _)| i)).await.ok().flatten()
    };
    if let Some(mut e) = found.and_then(|i| existing.into_iter().nth(i)) {
        e.last_opened_at = Some(now());
        if let Some(n) = given_name {
            e.name = n;
        }
        ctx.deps.store.upsert_project(&e).await?;
        projects_changed(ctx);
        return Ok(project_record(&e));
    }
    let name = given_name.or_else(|| canon.file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_else(|| "project".into());
    let pr = Project { id: new_id(), name, path: canon, created_at: now(), last_opened_at: Some(now()) };
    ctx.deps.store.upsert_project(&pr).await?;
    projects_changed(ctx);
    Ok(project_record(&pr))
}

pub(crate) async fn projects_remove(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let id = p_str(p, "id").or_else(|| p_str(p, "projectId")).ok_or_else(|| RpcError::invalid("id required"))?;
    let _g = register_lock().lock().await;
    let exists = ctx.deps.store.list_projects().await?.iter().any(|x| x.id == id);
    if exists {
        ctx.deps.store.delete_project(id).await?;
        projects_changed(ctx);
    }
    Ok(json!({ "removed": exists }))
}

pub(crate) async fn projects_rename(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let id = p_str(p, "projectId").or_else(|| p_str(p, "id")).ok_or_else(|| RpcError::invalid("projectId required"))?;
    let tr = crate::translate::prefers_turkish(ctx);
    let name = typed_name(opt_text(p, "name", tr)?, PROJECT_NAME_MAX, tr)?
        .ok_or_else(|| RpcError::invalid(say(tr, "A project needs a name.", "Projenin bir adı olmalı.")).with_detail_code("name_required"))?;
    let _g = register_lock().lock().await;
    let mut pr = ctx
        .deps
        .store
        .list_projects()
        .await?
        .into_iter()
        .find(|x| x.id == id)
        .ok_or_else(|| project_not_found(id, tr))?;
    pr.name = name;
    ctx.deps.store.upsert_project(&pr).await?;
    projects_changed(ctx);
    Ok(project_record(&pr))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_folder_written_two_ways_is_the_same_project() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("proj");
        std::fs::create_dir_all(a.join("sub")).unwrap();
        assert!(same_folder(&a, &a.join("sub").join("..")));
        assert!(!same_folder(&a, &a.join("sub")));
        assert!(!same_folder(&a, &dir.path().join("missing")));
        #[cfg(unix)]
        {
            let link = dir.path().join("link");
            std::os::unix::fs::symlink(&a, &link).unwrap();
            assert!(same_folder(&a, &link));
        }
    }

    #[test]
    fn names_are_trimmed_and_checked() {
        let name = |s: &str| typed_name(Some(s), PROJECT_NAME_MAX, false);
        assert_eq!(name("  Ödev projesi  ").unwrap().as_deref(), Some("Ödev projesi"));
        assert_eq!(name("   ").unwrap(), None);
        assert_eq!(typed_name(None, PROJECT_NAME_MAX, false).unwrap(), None);
        assert!(name(&"ş".repeat(PROJECT_NAME_MAX)).unwrap().is_some(), "the cap counts characters, not bytes");
        let long = typed_name(Some(&"a".repeat(PROJECT_NAME_MAX + 1)), PROJECT_NAME_MAX, true).unwrap_err();
        assert_eq!(long.details.unwrap()["code"], "name_too_long");
        assert!(long.message.starts_with("Ad çok uzun"), "{}", long.message);
        for bad in ["a\nb", "gnp\u{202E}exe", "a\u{200B}b", "\u{2066}x", "a\u{2028}b", "\u{200D}", "\u{3164}"] {
            assert_eq!(name(bad).unwrap_err().details.unwrap()["code"], HIDDEN_CHARS_CODE, "{bad:?}");
        }
        assert!(name("👩\u{200D}💻 işler").is_ok(), "emoji sequences use the joiner");
    }

    #[test]
    fn name_keys_ignore_turkish_letter_case() {
        assert_eq!(name_key("İSTANBUL IŞIK"), name_key("istanbul ışık"));
        assert_eq!(name_key("Review"), "review");
        assert_ne!(name_key("kos"), name_key("koş"));
    }

    #[test]
    fn verbatim_prefix_is_stripped() {
        assert_eq!(clean_path(PathBuf::from(r"\\?\C:\work")), PathBuf::from(r"C:\work"));
        assert_eq!(clean_path(PathBuf::from("/tmp/x")), PathBuf::from("/tmp/x"));
    }
}
