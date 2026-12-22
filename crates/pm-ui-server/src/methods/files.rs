//! `sessions.files.*` (the files panel of a coding session) and `environments.list`.
//!
//! The panel browses the session's working folder read-only: directory listings, text and image previews. Every
//! path is resolved under the folder (canonicalised, symlinks may not leave it). Sessions without a folder (the main
//! chat) have an empty panel.

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::ctx::UiCtx;
use crate::wire::*;

pub const METHODS: &[&str] = &["sessions.files.list", "sessions.files.get", "sessions.files.stat", "environments.list"];

const MAX_TEXT: u64 = 1024 * 1024;
const MAX_ENTRIES: usize = 500;
const MAX_SEARCH_HITS: usize = 200;
/// Directory entries a search looks at before it gives up (a session folder may be a whole home folder).
const MAX_SEARCH_VISITS: usize = 50_000;
/// Entries of one folder read before sorting; only the first `MAX_ENTRIES` of the sorted list are sent.
const MAX_SCAN: usize = 20_000;
/// Paths one `sessions.files.stat` checks (the protocol's limit; each one is a disk lookup).
const MAX_STAT: usize = 64;
/// Folders never listed or searched (huge or internal).
const SKIP: &[&str] = &[".git", "node_modules", "target", ".DS_Store"];

pub async fn dispatch(ctx: &Arc<UiCtx>, method: &str, p: &Value) -> Option<RpcResult> {
    Some(match method {
        "sessions.files.list" => list(ctx, p).await,
        "sessions.files.get" => get(ctx, p).await,
        "sessions.files.stat" => stat(ctx, p).await,
        // Polymind runs everything on this computer: there are no other environments to pick.
        "environments.list" => Ok(json!({ "environments": [], "profiles": [] })),
        _ => return None,
    })
}

async fn root_of(ctx: &Arc<UiCtx>, p: &Value) -> Result<(String, Option<PathBuf>), RpcError> {
    let key = p_str(p, "sessionKey").ok_or_else(|| RpcError::invalid("sessionKey required"))?;
    let meta = ctx.resolve_session(key, p_str(p, "agentId"), false).await?;
    let mut root = meta.cwd.clone();
    if root.is_none() {
        if let Some(pid) = &meta.project_id {
            if let Ok(projects) = ctx.deps.store.list_projects().await {
                root = projects.into_iter().find(|x| &x.id == pid).map(|x| x.path);
            }
        }
    }
    let root = root.and_then(|r| std::fs::canonicalize(r).ok()).filter(|r| r.is_dir());
    Ok((key.to_string(), root))
}

/// `rel` ("" or "a/b") resolved under `root`; None when it escapes, is absolute or does not exist.
pub(crate) fn resolve_under(root: &Path, rel: &str) -> Option<PathBuf> {
    let mut out = root.to_path_buf();
    // `\` and `:` are path syntax only on Windows. Elsewhere they are ordinary name characters (`back\slash.txt`,
    // `time 10:30.txt`); only a Windows drive ("C:") as the first part is still refused there.
    let rel = if cfg!(windows) { rel.replace('\\', "/") } else { rel.to_string() };
    for (i, c) in Path::new(&rel).components().enumerate() {
        match c {
            Component::Normal(p) if colon_refused(&p.to_string_lossy(), i == 0) => return None,
            Component::Normal(p) => out.push(p),
            Component::CurDir => {}
            _ => return None,
        }
    }
    let real = std::fs::canonicalize(&out).ok()?;
    real.starts_with(root).then_some(real)
}

/// Whether a path part with a colon is refused: any colon on Windows (drives, alternate data streams), elsewhere only a
/// drive-like first part such as "C:" (a Windows path pasted on macOS / Linux).
pub(crate) fn colon_refused(part: &str, first: bool) -> bool {
    if cfg!(windows) {
        return part.contains(':');
    }
    let b = part.as_bytes();
    first && b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

/// The path the panel asked for, relative to `root`. The panel may send back the absolute path `list` / `get`
/// reported: that is accepted only when it really lies under the root (compared by path components, so a sibling
/// folder such as `<root>-old` does not count). None for an absolute path outside the folder.
fn requested_rel(root: &Path, raw: &str) -> Option<String> {
    let p = Path::new(raw);
    if !p.is_absolute() {
        return Some(raw.trim_start_matches(['/', '\\']).to_string());
    }
    if let Ok(r) = p.strip_prefix(root) {
        return Some(r.to_string_lossy().into_owned());
    }
    // a non-canonical spelling of the root (macOS /tmp vs /private/tmp)
    let real = std::fs::canonicalize(p).ok()?;
    real.strip_prefix(root).ok().map(|r| r.to_string_lossy().into_owned())
}

/// The session a phone's file call (or new child session) works in: the methods whose folder is a session's folder.
/// `None` for every other method, and for calls that name a project instead (a `projectId` is looked up in the list of
/// registered projects, so it cannot point anywhere else).
fn device_session_key<'a>(method: &str, p: &'a Value) -> Option<&'a str> {
    match method {
        m if m.starts_with("polymind.ide.") || m.starts_with("sessions.files.") => p_str(p, "sessionKey"),
        // a child session inherits its parent's folder (pm-engine `create_session`), a fork copies it
        "sessions.create" => p_str(p, "parentSessionKey"),
        "sessions.fork" => p_str(p, "sessionKey"),
        _ => None,
    }
}

/// Whether `folder` is a registered project folder or lies inside one. Both sides are compared canonicalised (so
/// `/tmp` and `/private/tmp`, or a symlink, cannot tell a different story) and by path components (`<root>-old` is not
/// inside `<root>`). A folder that does not exist any more is outside: nothing can be read there anyway.
pub(crate) fn inside_registered(folder: &Path, projects: &[PathBuf]) -> bool {
    let Ok(real) = std::fs::canonicalize(folder) else { return false };
    projects.iter().filter_map(|p| std::fs::canonicalize(p).ok()).any(|root| real.starts_with(&root))
}

/// A phone reaches files only inside registered projects (docs/REMOTE_ACCESS.md section 5). The method policy already
/// keeps a phone from naming a free folder (`sessions.create` with `cwd`, `projects.register`, `fs.listDir`); this
/// closes the way through an existing session: a desktop chat that runs in some other folder of this computer cannot
/// be read, listed or searched from a phone, and a phone cannot start a child session or a fork of it (the child would
/// inherit that folder and its "read in the project" approvals). Sessions without a folder of their own pass: their
/// folder is their registered project, or none.
pub(crate) async fn device_folder_guard(ctx: &Arc<UiCtx>, method: &str, p: &Value) -> Result<(), RpcError> {
    let Some(key) = device_session_key(method, p) else { return Ok(()) };
    // an unknown session is reported by the method itself, with its usual error
    let Ok(meta) = ctx.resolve_session(key, p_str(p, "agentId"), false).await else { return Ok(()) };
    let Some(cwd) = meta.cwd.clone() else { return Ok(()) };
    let projects: Vec<PathBuf> = ctx.deps.store.list_projects().await?.into_iter().map(|x| x.path).collect();
    let inside = tokio::task::spawn_blocking(move || inside_registered(&cwd, &projects)).await.unwrap_or(false);
    if inside {
        return Ok(());
    }
    let tr = crate::translate::prefers_turkish(ctx);
    let message = if tr {
        "Bu sohbetin klasörü kayıtlı bir proje değil: telefondan yalnızca kayıtlı projelerdeki dosyalara erişilebilir"
    } else {
        "this chat's folder is not a registered project: a phone can only reach files in registered projects"
    };
    Err(RpcError::new(crate::remote::codes::METHOD_DENIED, message).with_details(json!({ "code": crate::remote::codes::METHOD_DENIED, "reason": "outside_project", "method": method })))
}

fn not_found(tr: bool, what: &str) -> RpcError {
    RpcError::invalid(match (what, tr) {
        ("folder", true) => "Bu oturumun klasöründe böyle bir klasör yok",
        ("folder", false) => "folder not found in this session",
        ("file", true) => "Bu oturumun klasöründe böyle bir dosya yok",
        ("file", false) => "file not found in this session",
        (_, true) => "Bu sohbetin bir proje klasörü yok",
        (_, false) => "this chat has no project folder",
    })
}

fn rel_of(root: &Path, p: &Path) -> String {
    p.strip_prefix(root).map(|r| if cfg!(windows) { r.to_string_lossy().replace('\\', "/") } else { r.to_string_lossy().into_owned() }).unwrap_or_default()
}

fn mtime_ms(md: &std::fs::Metadata) -> Option<u64> {
    md.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64)
}

fn entry_json(root: &Path, path: &Path, md: &std::fs::Metadata) -> Value {
    let mut v = json!({
        "path": rel_of(root, path),
        "name": path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        "kind": if md.is_dir() { "directory" } else { "file" },
    });
    if md.is_file() {
        v["size"] = json!(md.len());
    }
    if let Some(t) = mtime_ms(md) {
        v["updatedAtMs"] = json!(t);
    }
    v
}

fn skipped(name: &str) -> bool {
    SKIP.contains(&name)
}

async fn list(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let (key, root) = root_of(ctx, p).await?;
    let Some(root) = root else {
        return Ok(json!({ "sessionKey": key, "files": [], "browser": { "path": "", "entries": [] } }));
    };
    let raw = p.get("path").and_then(Value::as_str).unwrap_or("").trim().to_string();
    let search = p_str(p, "search").map(str::to_string);
    let tr = crate::translate::prefers_turkish(ctx);
    tokio::task::spawn_blocking(move || -> RpcResult {
        // the panel may send back the absolute `root` it was given, or a folder under it; any other leading-slash
        // path ("/src") is read as relative to the folder, as before
        let rel = requested_rel(&root, &raw).unwrap_or_else(|| raw.clone());
        let dir = resolve_under(&root, rel.trim_matches(['/', '\\'])).filter(|d| d.is_dir()).ok_or_else(|| not_found(tr, "folder"))?;
        // file names match ignoring case and accents ("sirket" finds "Şirket.md")
        let needle = search.as_deref().map(|q| super::sessions::fold_with(q, true).0);
        let mut entries: Vec<Value> = Vec::new();
        let mut truncated = false;
        if let Some(q) = &needle {
            let mut stack = vec![dir.clone()];
            let mut visited = 0usize;
            'walk: while let Some(d) = stack.pop() {
                let Ok(rd) = std::fs::read_dir(&d) else { continue };
                for e in rd.flatten() {
                    visited += 1;
                    if visited > MAX_SEARCH_VISITS {
                        truncated = true;
                        break 'walk;
                    }
                    let name = e.file_name().to_string_lossy().into_owned();
                    if skipped(&name) {
                        continue;
                    }
                    let Ok(md) = e.metadata() else { continue };
                    if md.is_dir() && !md.file_type().is_symlink() {
                        stack.push(e.path());
                    }
                    if super::sessions::fold_with(&name, true).0.contains(q.as_str()) {
                        entries.push(entry_json(&root, &e.path(), &md));
                        if entries.len() >= MAX_SEARCH_HITS {
                            truncated = true;
                            break 'walk;
                        }
                    }
                }
            }
        } else if let Ok(rd) = std::fs::read_dir(&dir) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if skipped(&name) {
                    continue;
                }
                // follow a symlink only when its target stays inside the folder
                let Ok(real) = std::fs::canonicalize(e.path()) else { continue };
                if !real.starts_with(&root) {
                    continue;
                }
                let Ok(md) = std::fs::metadata(&real) else { continue };
                entries.push(entry_json(&root, &e.path(), &md));
                if entries.len() >= MAX_SCAN {
                    truncated = true;
                    break;
                }
            }
        }
        // sort first, then cut: a big folder shows its folders and the alphabetically first files, not a random part
        entries.sort_by(|a, b| {
            let dir = |v: &Value| v["kind"] == "directory";
            dir(b).cmp(&dir(a)).then_with(|| a["name"].as_str().unwrap_or("").to_lowercase().cmp(&b["name"].as_str().unwrap_or("").to_lowercase()))
        });
        if search.is_none() && entries.len() > MAX_ENTRIES {
            entries.truncate(MAX_ENTRIES);
            truncated = true;
        }
        let here = rel_of(&root, &dir);
        let mut browser = json!({ "path": here, "entries": entries });
        if !here.is_empty() {
            let parent = here.rsplit_once('/').map(|(a, _)| a.to_string()).unwrap_or_default();
            browser["parentPath"] = json!(parent);
        }
        if let Some(q) = search {
            browser["search"] = json!(q);
        }
        if truncated {
            browser["truncated"] = json!(true);
        }
        Ok(json!({
            "sessionKey": key,
            "root": root.display().to_string(),
            "gitCheckout": root.join(".git").exists(),
            "files": [],
            "browser": browser,
        }))
    })
    .await
    .map_err(|e| RpcError::unavailable(e.to_string()))?
}

fn mime_of(path: &Path) -> String {
    mime_guess::from_path(path).first_or_octet_stream().to_string()
}

/// File preview: text up to 1 MB as UTF-8, images up to 1 MB as base64, everything else metadata only.
fn file_json(root: &Path, path: &Path, with_content: bool) -> Value {
    let md = std::fs::metadata(path).ok();
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mime = mime_of(path);
    let mut v = json!({ "path": rel_of(root, path), "name": name, "kind": "read", "missing": md.is_none(), "mimeType": mime });
    let Some(md) = md else { return v };
    v["size"] = json!(md.len());
    if let Some(t) = mtime_ms(&md) {
        v["updatedAtMs"] = json!(t);
    }
    if !with_content || !md.is_file() {
        return v;
    }
    if md.len() > MAX_TEXT {
        v["previewKind"] = json!("unsupported");
        return v;
    }
    let Ok(bytes) = std::fs::read(path) else {
        v["previewKind"] = json!("unsupported");
        return v;
    };
    let hash: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
    v["hash"] = json!(hash);
    if mime.starts_with("image/") && mime != "image/svg+xml" {
        use base64::Engine as _;
        v["content"] = json!(base64::engine::general_purpose::STANDARD.encode(&bytes));
        v["contentEncoding"] = json!("base64");
        v["previewKind"] = json!("image");
    } else if let Ok(text) = String::from_utf8(bytes) {
        v["content"] = json!(text);
        v["contentEncoding"] = json!("utf8");
        v["previewKind"] = json!("text");
    } else {
        v["previewKind"] = json!("unsupported");
    }
    v
}

async fn get(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let (key, root) = root_of(ctx, p).await?;
    let tr = crate::translate::prefers_turkish(ctx);
    let root = root.ok_or_else(|| not_found(tr, "root"))?;
    let raw = p_str(p, "path").ok_or_else(|| RpcError::invalid("path required"))?.to_string();
    tokio::task::spawn_blocking(move || -> RpcResult {
        let path = requested_rel(&root, &raw).and_then(|rel| resolve_under(&root, &rel)).filter(|f| f.is_file()).ok_or_else(|| not_found(tr, "file"))?;
        Ok(json!({ "sessionKey": key, "root": root.display().to_string(), "file": file_json(&root, &path, true) }))
    })
    .await
    .map_err(|e| RpcError::unavailable(e.to_string()))?
}

async fn stat(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let (key, root) = root_of(ctx, p).await?;
    let wanted: Vec<String> = p
        .get("files")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|f| f.get("path").and_then(Value::as_str)).map(str::to_string).take(MAX_STAT).collect())
        .unwrap_or_default();
    let files = tokio::task::spawn_blocking(move || -> Vec<Value> {
        wanted
            .into_iter()
            .map(|path| {
                let status = match &root {
                    None => "unknown",
                    Some(r) => match requested_rel(r, &path).and_then(|rel| resolve_under(r, &rel)) {
                        Some(f) if f.is_file() => "file",
                        _ => "missing",
                    },
                };
                json!({ "path": path, "status": status })
            })
            .collect()
    })
    .await
    .map_err(|e| RpcError::unavailable(e.to_string()))?;
    Ok(json!({ "sessionKey": key, "files": files }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_cannot_leave_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::create_dir(root.join("src")).unwrap();
        std::fs::write(root.join("src").join("a.rs"), "fn main() {}").unwrap();
        assert!(resolve_under(&root, "src/a.rs").is_some());
        assert!(resolve_under(&root, "").is_some());
        assert!(resolve_under(&root, "../x").is_none());
        assert!(resolve_under(&root, "src/../../x").is_none());
        assert!(resolve_under(&root, "/etc/passwd").is_none());
        assert!(resolve_under(&root, "C:/Windows").is_none());
        #[cfg(unix)]
        {
            let outside = tempfile::tempdir().unwrap();
            std::fs::write(outside.path().join("secret"), "x").unwrap();
            std::os::unix::fs::symlink(outside.path(), root.join("link")).unwrap();
            assert!(resolve_under(&root, "link/secret").is_none(), "a symlink must not lead out of the project");
        }
    }

    #[test]
    fn requested_paths_are_relative_to_the_root() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap().join("proj");
        std::fs::create_dir(&root).unwrap();
        assert_eq!(requested_rel(&root, "src/a.rs").as_deref(), Some("src/a.rs"));
        assert_eq!(requested_rel(&root, &root.join("src/a.rs").display().to_string()).as_deref(), Some("src/a.rs"));
        // a sibling folder whose name starts with the root's name is not inside it
        assert_eq!(requested_rel(&root, &format!("{}-old/x", root.display())), None);
        #[cfg(unix)]
        assert_eq!(requested_rel(&root, "/etc/passwd"), None);
    }

    #[test]
    fn only_registered_project_folders_count_for_a_phone() {
        let dir = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(dir.path()).unwrap();
        let proj = base.join("proj");
        std::fs::create_dir_all(proj.join("src")).unwrap();
        std::fs::create_dir_all(base.join("proj-old")).unwrap();
        std::fs::create_dir_all(base.join("home")).unwrap();
        let projects = vec![proj.clone()];
        assert!(inside_registered(&proj, &projects));
        assert!(inside_registered(&proj.join("src"), &projects));
        assert!(!inside_registered(&base.join("proj-old"), &projects), "a sibling with the same prefix is outside");
        assert!(!inside_registered(&base.join("home"), &projects));
        assert!(!inside_registered(&base, &projects), "the parent of a project is outside");
        assert!(!inside_registered(&base.join("gone"), &projects), "a missing folder is outside");
        assert!(!inside_registered(&proj.join("src").join(".."), &[]), "no projects: nothing is inside");
        #[cfg(unix)]
        {
            // a link inside the project that points out of it is judged by where it leads
            std::os::unix::fs::symlink(base.join("home"), proj.join("escape")).unwrap();
            assert!(!inside_registered(&proj.join("escape"), &projects));
        }
        assert_eq!(device_session_key("polymind.ide.file.read", &json!({ "sessionKey": "k" })), Some("k"));
        assert_eq!(device_session_key("sessions.files.list", &json!({ "sessionKey": "k" })), Some("k"));
        assert_eq!(device_session_key("sessions.create", &json!({ "parentSessionKey": "k" })), Some("k"));
        assert_eq!(device_session_key("sessions.fork", &json!({ "sessionKey": "k" })), Some("k"));
        assert_eq!(device_session_key("polymind.ide.tree", &json!({ "projectId": "p" })), None);
        assert_eq!(device_session_key("chat.history", &json!({ "sessionKey": "k" })), None);
    }

    #[test]
    fn previews_text_and_skips_binary() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::write(root.join("a.txt"), "hello").unwrap();
        std::fs::write(root.join("b.bin"), [0xff, 0xfe, 0x00, 0x01]).unwrap();
        let t = file_json(&root, &root.join("a.txt"), true);
        assert_eq!((t["previewKind"].as_str(), t["content"].as_str()), (Some("text"), Some("hello")));
        assert_eq!(t["hash"].as_str().map(str::len), Some(64));
        let b = file_json(&root, &root.join("b.bin"), true);
        assert_eq!(b["previewKind"], "unsupported");
        assert!(b.get("content").is_none());
    }
}
