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
    for c in Path::new(&rel.replace('\\', "/")).components() {
        match c {
            Component::Normal(p) if p.to_string_lossy().contains(':') => return None,
            Component::Normal(p) => out.push(p),
            Component::CurDir => {}
            _ => return None,
        }
    }
    let real = std::fs::canonicalize(&out).ok()?;
    real.starts_with(root).then_some(real)
}

fn rel_of(root: &Path, p: &Path) -> String {
    p.strip_prefix(root).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_default()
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
    let rel = p.get("path").and_then(Value::as_str).unwrap_or("").trim_matches('/').to_string();
    let search = p_str(p, "search").map(str::to_lowercase);
    tokio::task::spawn_blocking(move || -> RpcResult {
        let dir = resolve_under(&root, &rel).filter(|d| d.is_dir()).ok_or_else(|| RpcError::invalid("folder not found in this session"))?;
        let mut entries: Vec<Value> = Vec::new();
        let mut truncated = false;
        if let Some(q) = &search {
            let mut stack = vec![dir.clone()];
            'walk: while let Some(d) = stack.pop() {
                let Ok(rd) = std::fs::read_dir(&d) else { continue };
                for e in rd.flatten() {
                    let name = e.file_name().to_string_lossy().into_owned();
                    if skipped(&name) {
                        continue;
                    }
                    let Ok(md) = e.metadata() else { continue };
                    if md.is_dir() && !md.file_type().is_symlink() {
                        stack.push(e.path());
                    }
                    if name.to_lowercase().contains(q.as_str()) {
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
                let mut v = entry_json(&root, &e.path(), &md);
                v["path"] = json!(rel_of(&root, &e.path()));
                entries.push(v);
                if entries.len() >= MAX_ENTRIES {
                    truncated = true;
                    break;
                }
            }
        }
        entries.sort_by(|a, b| {
            let dir = |v: &Value| v["kind"] == "directory";
            dir(b).cmp(&dir(a)).then_with(|| a["name"].as_str().unwrap_or("").to_lowercase().cmp(&b["name"].as_str().unwrap_or("").to_lowercase()))
        });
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
    let root = root.ok_or_else(|| RpcError::invalid("this chat has no project folder"))?;
    let raw = p_str(p, "path").ok_or_else(|| RpcError::invalid("path required"))?.to_string();
    // The panel may send the absolute path it was given by `list`/`stat`: strip the project root first.
    let rel = raw.strip_prefix(&root.display().to_string()).unwrap_or(&raw).trim_start_matches('/').to_string();
    tokio::task::spawn_blocking(move || -> RpcResult {
        let path = resolve_under(&root, &rel).filter(|f| f.is_file()).ok_or_else(|| RpcError::invalid("file not found in this session"))?;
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
        .map(|a| a.iter().filter_map(|f| f.get("path").and_then(Value::as_str)).map(str::to_string).collect())
        .unwrap_or_default();
    let files: Vec<Value> = wanted
        .into_iter()
        .map(|path| {
            let status = match &root {
                None => "unknown",
                Some(r) => {
                    let rel = path.strip_prefix(&r.display().to_string()).map(|s| s.trim_start_matches('/')).unwrap_or(path.trim_start_matches('/'));
                    match resolve_under(r, rel) {
                        Some(f) if f.is_file() => "file",
                        _ => "missing",
                    }
                }
            };
            json!({ "path": path, "status": status })
        })
        .collect();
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
